//! The commands that work without a window.
//!
//! Everything they print goes through `out` and comes from the message
//! tables; a failure comes back in the user's words, for the caller to
//! print.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use deinklang_dsp::{SAMPLE_RATES, VoiceChain};
use deinklang_engine::{InputDevice, Names, SAMPLE_RATE};
use deinklang_service::audio::{Audio, System};
use deinklang_service::client::{self, Patience, Quit, establish, nobody};
use deinklang_service::config::Config;
use deinklang_service::core::{Core, Report};
use deinklang_service::host::{Fault, Host};
use deinklang_service::hub::Hub;
use deinklang_service::link::Outage;
use deinklang_service::proto::{AudioState, Lifetime, Live, Notice, Role};
use deinklang_service::server::{Ended, Limits, Note, Stop, serve};
use deinklang_text::{Column, Message, OrList, Texts};

use crate::{explain, line};

/// How often `headless` prints the meters.
const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// Prints a line. `false` means nobody is reading any more (the output was
/// piped into something that has exited), which is a reason to stop quietly
/// rather than an error.
fn say(out: &mut dyn Write, line: &str) -> bool {
    writeln!(out, "{line}").is_ok()
}

pub fn devices(texts: Texts, out: &mut dyn Write) -> Result<(), String> {
    let inputs = deinklang_engine::inputs().map_err(|e| explain::audio(texts, &e))?;
    list(texts, &inputs, out);
    Ok(())
}

/// Prints the microphones: the name of each, and below it what to give to
/// `--input`.
fn list(texts: Texts, inputs: &[InputDevice], out: &mut dyn Write) {
    if inputs.is_empty() {
        say(out, &texts.say(Message::NoMicrophones));
    }
    for input in inputs {
        if !say(out, &format!("{}\n    {}", input.name, input.id)) {
            break;
        }
    }
}

/// Runs the chain without a window and prints the meters once per second.
/// `names` is what other programs are to call the virtual microphone.
pub fn headless(
    texts: Texts,
    names: Names,
    config: &Config,
    seconds: Option<u64>,
    out: &mut dyn Write,
) -> Result<(), String> {
    let microphone = names.microphone.clone();
    headless_on(
        System::new(names),
        REPORT_INTERVAL,
        texts,
        &microphone,
        config,
        seconds,
        out,
    )
}

/// [`headless`] on the given audio side, reporting every `interval`.
fn headless_on(
    audio: impl Audio,
    interval: Duration,
    texts: Texts,
    microphone: &str,
    config: &Config,
    seconds: Option<u64>,
    out: &mut dyn Write,
) -> Result<(), String> {
    // Without a place to write to: this command only reads the configuration.
    let mut core = Core::new(audio, config.clone(), None);
    core.watch(true);

    let rate = SAMPLE_RATE as f32;
    let delay_ms = config.effective_settings().latency_samples(rate) as f32 * 1000.0 / rate;
    let column = |value, width, decimals| Column {
        value,
        width,
        decimals,
        plus: false,
    };
    let started = Instant::now();
    let mut announced = false;
    let mut ticked = false;
    loop {
        if let AudioState::Failed(error) = core.status().audio {
            return Err(explain::audio(texts, &error));
        }
        while let Some(report) = core.next_report() {
            let heard = match report {
                Report::Live(Live {
                    meters: Some(m), ..
                }) => say(
                    out,
                    &texts.say(Message::Meters {
                        input: column(m.input_peak_db, 6, 1),
                        output: column(m.output_peak_db, 6, 1),
                        // The one stage that adds.
                        leveller: Column {
                            plus: true,
                            ..column(m.leveller_db, 5, 1)
                        },
                        gate: column(m.gate_db, 4, 1),
                        compressor: column(m.compressor_db, 4, 1),
                        deesser: column(m.deesser_db, 4, 1),
                        limiter: column(m.limiter_db, 4, 1),
                        voice: column(m.voice * 100.0, 3, 0),
                    }),
                ),
                Report::Live(Live { meters: None, .. }) => {
                    say(out, &texts.say(Message::WaitingForAudio))
                }
                _ => true,
            };
            if !heard {
                return Ok(());
            }
        }
        if !announced {
            announced = true;
            let announcement = texts.say(Message::Announcement {
                microphone,
                delay: column(delay_ms, 0, 1),
            });
            if !say(out, &announcement) {
                return Ok(());
            }
        }
        if ticked && seconds.is_some_and(|s| started.elapsed() >= Duration::from_secs(s)) {
            return Ok(());
        }
        std::thread::sleep(interval);
        core.tick(started.elapsed().as_secs_f64());
        ticked = true;
    }
}

/// What a service is started with.
pub struct ServiceStart {
    /// What other programs are to call the virtual microphone.
    pub microphone: String,
    pub config: Config,
    /// Where the configuration is kept.
    pub path: Option<PathBuf>,
    pub lifetime: Lifetime,
}

/// Does the processing for the windows of this user until it is told to
/// end: by `quit`, by the system, or, if a window started it for itself,
/// by its last window going. What it has to say for itself goes to `log`.
pub fn service<H: Host, A: Audio>(
    texts: Texts,
    host: &H,
    audio: impl FnOnce() -> A,
    start: ServiceStart,
    log: &mut dyn Write,
) -> Result<(), String> {
    let place = |fault: Fault| explain::place(texts, &fault);
    // First of all, so that being told to end while starting is ending in
    // order, like at any other time.
    let stop = Stop::new();
    let ask = stop.clone();
    host.on_stop(Box::new(move || ask.ask())).map_err(place)?;
    let claim = match host.claim() {
        Ok(claim) => claim,
        Err(Fault::Taken) => return taken(texts, host, start.lifetime),
        Err(fault) => return Err(place(fault)),
    };
    let listener = host.listen(&claim).map_err(place)?;
    if start.lifetime == Lifetime::WithWindows {
        // It is the window's, not the terminal's the window was started
        // from: what ends it is the window going.
        host.detach();
    }
    let file = start.path.as_ref().map(|path| path.display().to_string());
    // The service before this one may have gone a moment ago, and the
    // sound system not have noticed yet.
    let core = Core::new(audio(), start.config, start.path).expecting_a_predecessor();
    let hub = Hub::new(core, start.microphone, file, start.lifetime);
    let mut note = |note: Note| {
        let line = match note {
            Note::Started => Message::ServiceStarted {
                process: std::process::id(),
            },
            Note::Notice(Some(Notice::NotSaved(error))) => {
                let reason = explain::configuration(texts, &error);
                say(log, &texts.say(Message::NotSaved { reason: &reason }));
                return;
            }
            Note::Notice(None) => return,
            Note::Ending(Ended::Asked) => Message::ServiceEndsAsked,
            Note::Ending(Ended::Signal) => Message::ServiceEndsSignal,
            Note::Ending(Ended::Unused) => Message::ServiceEndsUnused,
        };
        say(log, &texts.say(line));
    };
    let ended = serve(hub, listener, claim, &stop, Limits::default(), &mut note);
    ended.map(drop).map_err(|error| {
        let detail = &error.to_string();
        texts.say(Message::ServiceNotStartedBecause { detail })
    })
}

/// What becomes of a service that finds another one running.
fn taken<H: Host>(texts: Texts, host: &H, lifetime: Lifetime) -> Result<(), String> {
    // Two windows that open at the same moment both find no service and
    // both start one. The second has nothing to do, and nothing to
    // complain about.
    if lifetime == Lifetime::WithWindows {
        return Ok(());
    }
    let theirs = host.dialer().ok().and_then(|dialer| {
        let tool = line::hello(Role::Tool);
        establish(
            &dialer,
            None,
            &tool,
            lifetime,
            &Patience::default(),
            &nobody(),
        )
        .ok()
    });
    Err(texts.say(match theirs {
        Some((_, welcome)) if welcome.service.lifetime == Lifetime::WithWindows => {
            Message::ServiceOfAWindowRuns
        }
        _ => Message::ServiceAlreadyRuns,
    }))
}

/// Says whether a service is running, and how it is doing. Whether one
/// is.
pub fn status<H: Host>(texts: Texts, host: &H, out: &mut dyn Write) -> Result<bool, String> {
    let dialer = host
        .dialer()
        .map_err(|fault| explain::place(texts, &fault))?;
    let tool = line::hello(Role::Tool);
    let patience = Patience::default();
    let welcome = match establish(&dialer, None, &tool, Lifetime::Stays, &patience, &nobody()) {
        Ok((_connection, welcome)) => welcome,
        Err(Outage::NoService) => {
            say(out, &texts.say(Message::NoService));
            return Ok(false);
        }
        Err(Outage::OtherVersion {
            program, process, ..
        }) => {
            let program = &program;
            say(
                out,
                &texts.say(Message::StatusOtherVersion { process, program }),
            );
            return Ok(true);
        }
        Err(outage) => return Err(explain::outage(texts, &outage)),
    };
    let service = &welcome.service;
    let failed;
    let lines = [
        Message::StatusService {
            process: service.process,
            program: &service.program,
        },
        Message::StatusWindows {
            windows: service.windows,
        },
        match &welcome.status.audio {
            AudioState::Running => Message::StatusSoundRunning {
                microphone: &welcome.microphone,
            },
            AudioState::Connecting => Message::StatusSoundConnecting,
            AudioState::Failed(error) => {
                failed = explain::audio(texts, error);
                Message::StatusSoundFailed { reason: &failed }
            }
        },
        if welcome.status.bypass {
            Message::StatusProcessingOff
        } else {
            Message::StatusProcessingOn
        },
        match service.lifetime {
            Lifetime::WithWindows => Message::StatusEndsWithWindows,
            Lifetime::Stays => Message::StatusEndsWhenAsked,
        },
        match &service.config_file {
            Some(file) => Message::StatusConfiguration { file },
            None => Message::StatusNoConfiguration,
        },
    ];
    for line in lines {
        if !say(out, &texts.say(line)) {
            break;
        }
    }
    Ok(true)
}

/// Asks the service to end and waits until it has.
pub fn quit<H: Host>(texts: Texts, host: &H, out: &mut dyn Write) -> Result<(), String> {
    let dialer = host
        .dialer()
        .map_err(|fault| explain::place(texts, &fault))?;
    let tool = line::hello(Role::Tool);
    let said = match client::quit(&dialer, &tool, &Patience::default()) {
        Ok(Quit::Ended) => Message::ServiceHasEnded,
        Ok(Quit::Nobody) => Message::NoService,
        Err(outage) => return Err(explain::outage(texts, &outage)),
    };
    say(out, &texts.say(said));
    Ok(())
}

/// Runs a recording through the chain, for comparing settings on the same
/// material. The chain runs at the rate of the recording, and the result
/// has that rate too.
pub fn process(texts: Texts, config: &Config, input: &Path, output: &Path) -> Result<(), String> {
    // What is wrong with a file, in the words of whoever found out.
    let problem = |file: &Path, detail: &dyn std::fmt::Display| {
        texts.say(Message::FileProblem {
            file: &file.display().to_string(),
            detail: &detail.to_string(),
        })
    };
    let mut reader = hound::WavReader::open(input).map_err(|e| problem(input, &e))?;
    let spec = reader.spec();
    let rate = spec.sample_rate as f32;
    if !deinklang_dsp::supports(rate) {
        return Err(texts.say(Message::RateNotSupported {
            file: &input.display().to_string(),
            rate: spec.sample_rate,
            rates: OrList(&SAMPLE_RATES),
        }));
    }
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1_i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|s| s as f32 * scale))
                .collect()
        }
    }
    .map_err(|e| problem(input, &e))?;
    // Several channels are mixed down to one.
    let channels = usize::from(spec.channels.max(1));
    let mut mono: Vec<f32> = samples
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();

    let mut chain = VoiceChain::new(rate, &config.effective_settings());
    // Feed silence at the end and cut the start, so that the result lines up
    // with the original.
    let latency = chain.latency_samples();
    mono.resize(mono.len() + latency, 0.0);
    let mut processed = vec![0.0; mono.len()];
    chain.process(&mono, &mut processed);

    let mut writer = hound::WavWriter::create(
        output,
        hound::WavSpec {
            channels: 1,
            sample_rate: spec.sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .map_err(|e| problem(output, &e))?;
    for &sample in &processed[latency..] {
        writer
            .write_sample(sample)
            .map_err(|e| problem(output, &e))?;
    }
    writer.finalize().map_err(|e| problem(output, &e))
}

#[cfg(test)]
mod tests {
    use deinklang_engine::MeterSnapshot;
    use deinklang_service::audio::Scripted;
    use deinklang_text::{Language, proof};

    use super::*;

    const SHORT: Duration = Duration::from_millis(1);

    fn printed(print: impl FnOnce(&mut dyn Write)) -> String {
        let mut out = Vec::new();
        print(&mut out);
        String::from_utf8(out).unwrap()
    }

    fn microphones() -> Vec<InputDevice> {
        vec![
            InputDevice {
                id: "usb-mic".into(),
                name: "USB microphone".into(),
            },
            InputDevice {
                id: "built-in".into(),
                name: "Built-in".into(),
            },
        ]
    }

    /// A moment in which every meter shows something.
    const SPEAKING: MeterSnapshot = MeterSnapshot {
        input_peak_db: -20.04,
        input_rms_db: -30.0,
        output_peak_db: -6.5,
        output_rms_db: -18.0,
        gate_db: 0.0,
        compressor_db: 3.3,
        deesser_db: 1.5,
        limiter_db: 0.5,
        leveller_db: 4.56,
        voice: 0.96,
        active: true,
    };

    /// An output that keeps what is printed. Once the first line is out
    /// (the program has announced itself and is listening), the meters
    /// show `moment`, if there is one.
    struct Listener {
        audio: Scripted,
        moment: Option<MeterSnapshot>,
        printed: Vec<u8>,
    }

    impl Write for Listener {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.moment.is_some() {
                self.audio.script().meters = self.moment;
            }
            self.printed.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What the tests say other programs call the virtual microphone.
    const MICROPHONE: &str = "Microphone of a test";

    /// What `headless` prints when it is given no time, and how it ends.
    /// Somebody speaks, if anybody is to.
    fn headless_with(
        texts: Texts,
        state: AudioState,
        speaks: bool,
    ) -> (String, Result<(), String>) {
        headless_at(texts, state, speaks.then_some(SPEAKING))
    }

    /// The same, with the meters at `moment` if there is one.
    fn headless_at(
        texts: Texts,
        state: AudioState,
        moment: Option<MeterSnapshot>,
    ) -> (String, Result<(), String>) {
        let audio = Scripted::new(state);
        let mut out = Listener {
            audio: audio.clone(),
            moment,
            printed: Vec::new(),
        };
        let config = Config::default();
        let ended = headless_on(audio, SHORT, texts, MICROPHONE, &config, Some(0), &mut out);
        out.flush().unwrap();
        (String::from_utf8(out.printed).unwrap(), ended)
    }

    #[test]
    fn the_microphones_are_listed_with_what_to_ask_for() {
        for language in Language::ALL {
            let texts = Texts::new(language);
            assert_eq!(
                printed(|out| list(texts, &microphones(), out)),
                "USB microphone\n    usb-mic\nBuilt-in\n    built-in\n"
            );
        }
        let none = |language| printed(|out| list(Texts::new(language), &[], out));
        assert_eq!(none(Language::En), "No microphones found.\n");
        assert_eq!(none(Language::De), "Keine Mikrofone gefunden.\n");
    }

    #[test]
    fn headless_speaks_the_language_it_is_given() {
        let running = |language, speaks| {
            let (printed, ended) = headless_with(Texts::new(language), AudioState::Running, speaks);
            assert_eq!(ended, Ok(()));
            printed
        };
        assert_eq!(
            running(Language::En, true),
            "Running. Select \"Microphone of a test\" as the microphone in your voice chat. \
             Processing delay: 22.5 ms. Press Ctrl+C to stop.\n\
             in  -20.0 dBFS | out   -6.5 dBFS | level  +4.6 | gate  0.0 | comp  3.3 | \
             de-ess  1.5 | limit  0.5 | voice  96%\n"
        );
        assert_eq!(
            running(Language::De, true),
            "Läuft. Wähle im Voice-Chat „Microphone of a test“ als Mikrofon. \
             Verzögerung durch die Bearbeitung: 22,5 ms. Beenden mit Strg+C.\n\
             In  -20,0 dBFS | Out   -6,5 dBFS | Leveller  +4,6 | Gate  0,0 | Komp.  3,3 | \
             De-Esser  1,5 | Limiter  0,5 | Stimme  96 %\n"
        );

        // English is for terminals that say nothing about themselves, too.
        assert!(running(Language::En, true).is_ascii());

        // Without audio there are no meters to print.
        let waiting = running(Language::En, false);
        assert!(
            waiting.ends_with("to stop.\nwaiting for audio ...\n"),
            "{waiting}"
        );
        let waiting = running(Language::De, false);
        assert!(
            waiting.ends_with("Strg+C.\nwarte auf Ton ...\n"),
            "{waiting}"
        );
    }

    #[test]
    fn the_leveller_s_column_shows_the_leveller_s_gain_and_no_other_meter() {
        // Nobody speaks and no stage has anything to do.
        let resting = MeterSnapshot {
            input_peak_db: -60.0,
            input_rms_db: -70.0,
            output_peak_db: -60.0,
            output_rms_db: -70.0,
            gate_db: 0.0,
            compressor_db: 0.0,
            deesser_db: 0.0,
            limiter_db: 0.0,
            leveller_db: 0.0,
            voice: 0.0,
            active: true,
        };
        // The columns of the line of meters that `moment` makes.
        let columns = |moment: MeterSnapshot| -> Vec<String> {
            let texts = Texts::new(Language::En);
            let (printed, ended) = headless_at(texts, AudioState::Running, Some(moment));
            assert_eq!(ended, Ok(()));
            let line = printed.lines().nth(1).expect("no line of meters");
            line.split(" | ").map(str::to_owned).collect()
        };
        // Which columns differ from those of the moment of rest.
        let at_rest = columns(resting);
        let moved = |moment: MeterSnapshot| -> Vec<usize> {
            let now = columns(moment);
            assert_eq!(now.len(), at_rest.len());
            (0..now.len())
                .filter(|&index| now[index] != at_rest[index])
                .collect()
        };
        assert_eq!(at_rest.len(), 8);
        assert_eq!(at_rest[2], "level   0.0");

        // The leveller at work moves its own column and no other ...
        let lifting = MeterSnapshot {
            leveller_db: 7.5,
            ..resting
        };
        assert_eq!(columns(lifting)[2], "level  +7.5");
        assert_eq!(moved(lifting), [2]);
        // ... and no other stage at work moves the leveller's.
        type Set = fn(&mut MeterSnapshot);
        let others: [(usize, Set); 4] = [
            (3, |m| m.gate_db = 7.5),
            (4, |m| m.compressor_db = 7.5),
            (5, |m| m.deesser_db = 7.5),
            (6, |m| m.limiter_db = 7.5),
        ];
        for (column, set) in others {
            let mut working = resting;
            set(&mut working);
            assert_eq!(moved(working), [column]);
        }
    }

    #[test]
    fn headless_ends_with_the_reason_when_audio_fails() {
        let failed = |error: deinklang_engine::Error, language| {
            headless_with(Texts::new(language), AudioState::Failed(error), false)
        };
        let another = deinklang_engine::Error::AlreadyRunning;
        assert_eq!(
            failed(another.clone(), Language::En),
            (
                String::new(),
                Err("another instance of Deinklang is already running".to_owned())
            )
        );
        assert_eq!(
            failed(another, Language::De),
            (
                String::new(),
                Err("es läuft schon eine andere Instanz von Deinklang".to_owned())
            )
        );
        // What the audio system said stays as it said it.
        let refused = deinklang_engine::Error::Backend("PipeWire: refused".into());
        assert_eq!(
            failed(refused, Language::De).1,
            Err("PipeWire: refused".to_owned())
        );
    }

    #[test]
    fn headless_stops_when_nobody_reads() {
        // An output whose other end is closed.
        let (reader, mut closed) = std::io::pipe().unwrap();
        drop(reader);
        let audio = Scripted::new(AudioState::Running);
        let texts = Texts::new(Language::En);
        let config = Config::default();
        // It ends with the announcement that goes nowhere, although it
        // was given all the time in the world.
        let ended = headless_on(
            audio.clone(),
            SHORT,
            texts,
            MICROPHONE,
            &config,
            None,
            &mut closed,
        );
        assert_eq!(ended, Ok(()));
        // The meters were only read to forget what had piled up.
        assert_eq!(audio.script().meter_readings, 1);
    }

    #[test]
    fn everything_the_commands_print_comes_from_the_message_tables() {
        for language in Language::ALL {
            let texts = Texts::proof(language);
            // Names and identifiers of microphones are theirs, not ours.
            let listed = printed(|out| list(texts, &[], out));
            assert_eq!(proof::stray(&listed), None, "{listed}");

            let (speaking, _) = headless_with(texts, AudioState::Running, true);
            let (waiting, _) = headless_with(texts, AudioState::Running, false);
            assert_ne!(speaking, waiting);
            // The name of the virtual microphone is handed in: it is what
            // the voice chat lists, in the language of the system.
            for line in speaking.lines().chain(waiting.lines()) {
                let stray = proof::stray_besides(line, &[MICROPHONE]);
                assert_eq!(stray, None, "{line}");
            }
            assert_eq!(speaking.lines().count() + waiting.lines().count(), 4);
            assert!(proof::stray(&speaking).is_some(), "{speaking}");

            let directory = std::env::temp_dir().join(format!(
                "{}-cli-{}-{}",
                deinklang_engine::identity::ID,
                std::process::id(),
                language.tag()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let config = Config::default();
            let missing = directory.join("missing.wav");
            let refused = process(texts, &config, &missing, &directory.join("out.wav"));
            let refused = refused.unwrap_err();
            // The name of the file, and what the library that reads it
            // says about it, are theirs.
            let said = hound::WavReader::open(&missing).err().unwrap().to_string();
            let names = [missing.display().to_string(), said];
            assert_eq!(proof::stray_besides(&refused, &names), None, "{refused}");
            assert!(proof::stray_besides(&refused, &names[..1]).is_some());

            // A recording at a rate the chain does not run at.
            let odd = directory.join("odd.wav");
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 50_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            hound::WavWriter::create(&odd, spec)
                .unwrap()
                .finalize()
                .unwrap();
            let refused = process(texts, &config, &odd, &directory.join("out.wav"));
            let refused = refused.unwrap_err();
            let names = [odd.display().to_string()];
            assert_eq!(proof::stray_besides(&refused, &names), None, "{refused}");
            assert!(refused.contains("50000 Hz"), "{refused}");
            std::fs::remove_dir_all(&directory).unwrap();
        }
    }
}
