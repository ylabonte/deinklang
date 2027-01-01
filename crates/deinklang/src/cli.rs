//! The commands that work without a window.
//!
//! Everything they print goes through `out` and comes from the message
//! tables; a failure comes back in the user's words, for the caller to
//! print.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use deinklang_dsp::{SAMPLE_RATES, VoiceChain};
use deinklang_engine::InputDevice;
use deinklang_service::audio::{Audio, Leaving};
use deinklang_service::client::{self, Order, Patience, Quit, establish, nobody};
use deinklang_service::config::Config;
use deinklang_service::core::{Core, Report};
use deinklang_service::host::{Fault, Host};
use deinklang_service::hub::Hub;
use deinklang_service::link::Outage;
use deinklang_service::proto::{
    AudioState, Delivery, Lifetime, Live, Notice, ProcessorTrouble, Role, Status, Trouble,
};
use deinklang_service::server::{Ended, Limits, Note, Stop, serve};
use deinklang_text::{Column, Message, OrList, Texts};

use crate::{explain, line, native};

/// How often `headless` prints the meters.
const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// Prints a line. `false` means nobody is reading any more (the output was
/// piped into something that has exited), which is a reason to stop quietly
/// rather than an error.
fn say(out: &mut dyn Write, line: &str) -> bool {
    writeln!(out, "{line}").is_ok()
}

pub fn devices(texts: Texts, out: &mut dyn Write) -> Result<(), String> {
    let inputs = native::inputs().map_err(|e| explain::audio(texts, &e))?;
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
pub fn headless(
    texts: Texts,
    audio: impl Audio,
    config: &Config,
    seconds: Option<u64>,
    out: &mut dyn Write,
) -> Result<(), String> {
    headless_on(audio, REPORT_INTERVAL, texts, config, seconds, out)
}

/// [`headless`] on the given audio side, reporting every `interval`.
fn headless_on(
    audio: impl Audio,
    interval: Duration,
    texts: Texts,
    config: &Config,
    seconds: Option<u64>,
    out: &mut dyn Write,
) -> Result<(), String> {
    // Without a place to write to: this command only reads the configuration.
    let mut core = Core::new(audio, config.clone(), None);
    let ended = report(&mut core, interval, texts, config, seconds, out);
    // Nobody has asked for the original microphone.
    core.leave(Leaving::SessionEnds);
    ended
}

/// Runs `core` and prints what it reports, until the time is over, nobody
/// reads along any more or there is nothing left to run.
fn report(
    core: &mut Core<impl Audio>,
    interval: Duration,
    texts: Texts,
    config: &Config,
    seconds: Option<u64>,
    out: &mut dyn Write,
) -> Result<(), String> {
    core.watch(true);

    let column = |value, width, decimals| Column {
        value,
        width,
        decimals,
        plus: false,
    };
    let started = Instant::now();
    let mut announced = false;
    let mut ticked = false;
    let mut told = None;
    loop {
        let status = core.status();
        let goes_on = status.audio.has_sound();
        match &status.audio {
            AudioState::Failed(Trouble::Engine(error)) => return Err(explain::audio(texts, error)),
            // One program goes without the processing, the others do not:
            // worth a line, and no end.
            AudioState::Failed(Trouble::Processor(trouble)) if goes_on => {
                if told.as_ref() != Some(trouble) {
                    if !say(out, &processor(texts, trouble, &status)) {
                        return Ok(());
                    }
                    told = Some(trouble.clone());
                }
            }
            AudioState::Failed(Trouble::Processor(trouble)) => {
                return Err(processor(texts, trouble, &status));
            }
            AudioState::NotAttached => return Err(not_set_up(texts)),
            // It goes on by itself when the setup is done.
            AudioState::Connecting
            | AudioState::SettingUp(_)
            | AudioState::Running
            | AudioState::Ready => told = None,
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
            let rate = status.rate as f32;
            let delay_ms = config.effective_settings().latency_samples(rate) as f32 * 1000.0 / rate;
            let delay = column(delay_ms, 0, 1);
            let announcement = texts.say(match &core.delivery() {
                Delivery::Virtual { name } => Message::Announcement {
                    microphone: name,
                    delay,
                },
                Delivery::Direct => Message::AnnouncementInPlace { delay },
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

/// What is wrong with the microphone that is processed in place, for a
/// terminal: with ordinary spaces, which every program that reads along
/// knows.
fn processor(texts: Texts, trouble: &ProcessorTrouble, status: &Status) -> String {
    explain::processor(texts, trouble, status.processed.as_ref()).replace('\u{a0}', " ")
}

/// Why there is no sound while no microphone is set up.
fn not_set_up(texts: Texts) -> String {
    let setup = explain::SETUP;
    texts.say(Message::NoMicrophoneSetUp { setup })
}

/// What a service is started with.
pub struct ServiceStart {
    pub config: Config,
    /// Where the configuration is kept.
    pub path: Option<PathBuf>,
    pub lifetime: Lifetime,
}

/// Does the processing for the windows of this user until it is told to
/// end, by `quit` or by the system, or until its last window has gone and it
/// does not go on alone ([`deinklang_service::hub::goes_on_alone`]). What it
/// has to say for itself goes to `log`.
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
    let core = Core::new(audio(), start.config, start.path)
        .saving_with(host.saving(&claim))
        .expecting_a_predecessor();
    let hub = Hub::new(core, file, start.lifetime);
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
            Note::Ending(Ended::Unused | Ended::Closed) => Message::ServiceEndsUnused,
        };
        say(log, &texts.say(line));
    };
    let ended = serve(hub, listener, claim, &stop, Limits::default(), &mut note);
    ended.map(drop).map_err(|error| refused(texts, &error))
}

/// What was found at the place of the service, or what to tell the user
/// about a place that cannot be used.
fn at_its_place<T>(texts: Texts, found: Result<T, Fault>) -> Result<T, String> {
    found.map_err(|fault| explain::place(texts, &fault))
}

/// What the system said when it would not let the service start.
fn refused(texts: Texts, error: &std::io::Error) -> String {
    let detail = &error.to_string();
    texts.say(Message::ServiceNotStartedBecause { detail })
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
        let order = Order::lasting(lifetime);
        establish(
            &dialer,
            None,
            &tool,
            &order,
            &Patience::default(),
            &nobody(),
        )
        .ok()
    });
    Err(texts.say(match theirs {
        Some((_, welcome))
            if welcome.service.lifetime == Lifetime::WithWindows && !welcome.service.goes_on =>
        {
            Message::ServiceOfAWindowRuns
        }
        _ => Message::ServiceAlreadyRuns,
    }))
}

/// Says whether a service is running, and how it is doing. Whether one
/// is.
pub fn status<H: Host>(texts: Texts, host: &H, out: &mut dyn Write) -> Result<bool, String> {
    let dialer = at_its_place(texts, host.dialer())?;
    let tool = line::hello(Role::Tool);
    let patience = Patience::default();
    // Nothing is started by asking, so nothing is ordered.
    let order = Order::lasting(Lifetime::Stays);
    let welcome = match establish(&dialer, None, &tool, &order, &patience, &nobody()) {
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
    let microphone = &explain::processed(texts, welcome.status.processed.as_ref());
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
            AudioState::Running => match &welcome.delivery {
                Delivery::Virtual { name } => Message::StatusSoundRunning { microphone: name },
                Delivery::Direct => Message::StatusSoundInPlace { microphone },
            },
            AudioState::Ready => Message::StatusSoundReady { microphone },
            AudioState::Connecting => Message::StatusSoundConnecting,
            AudioState::SettingUp(_) => Message::StatusSoundSettingUp,
            AudioState::NotAttached => {
                failed = not_set_up(texts);
                Message::StatusSoundFailed { reason: &failed }
            }
            AudioState::Failed(Trouble::Engine(error)) => {
                failed = explain::audio(texts, error);
                Message::StatusSoundFailed { reason: &failed }
            }
            AudioState::Failed(Trouble::Processor(trouble)) => {
                failed = processor(texts, trouble, &welcome.status);
                Message::StatusSoundProblem { problem: &failed }
            }
        },
        if welcome.status.bypass {
            Message::StatusProcessingOff
        } else {
            Message::StatusProcessingOn
        },
        if service.goes_on {
            Message::StatusEndsWhenAsked
        } else {
            Message::StatusEndsWithWindows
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
    let dialer = at_its_place(texts, host.dialer())?;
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

/// What the tests of the commands and of the window have in common: a
/// service on a thread, on a host in memory, with a scripted audio side.
#[cfg(test)]
pub mod testing {
    use std::thread::JoinHandle;

    use deinklang_service::audio::Scripted;
    use deinklang_service::client::Remote;
    use deinklang_service::host::memory::Memory;
    use deinklang_service::host::{Dial, Dialer};
    use deinklang_service::link::Link;

    use super::*;

    /// An audio side that nothing plays to and nobody listens to: for
    /// where one has to be named and none is used.
    pub fn unheard() -> Scripted {
        Scripted::new(AudioState::Connecting)
    }

    /// How long anything may take before a test gives up. Nothing waits
    /// this long unless something is broken.
    pub const PATIENCE: Duration = Duration::from_secs(30);

    #[track_caller]
    pub fn eventually<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
        let give_up = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < give_up, "gave up waiting for {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// A service on a thread of its own, with a scripted audio side.
    pub struct Serving {
        host: Memory,
        pub audio: Scripted,
        thread: Option<JoinHandle<(Result<(), String>, String)>>,
    }

    impl Serving {
        pub fn start(host: &Memory, texts: Texts, lifetime: Lifetime) -> Self {
            Self::start_with(host, texts, lifetime, None, AudioState::Running)
        }

        pub fn start_with(
            host: &Memory,
            texts: Texts,
            lifetime: Lifetime,
            path: Option<PathBuf>,
            state: AudioState,
        ) -> Self {
            let start = ServiceStart {
                config: Config::default(),
                path,
                lifetime,
            };
            Self::start_from(host, texts, start, state)
        }

        pub fn start_from(
            host: &Memory,
            texts: Texts,
            start: ServiceStart,
            state: AudioState,
        ) -> Self {
            let audio = Scripted::new(state);
            let thread = {
                let (host, audio) = (host.clone(), audio.clone());
                std::thread::spawn(move || {
                    let mut log = Vec::new();
                    let ended = service(texts, &host, || audio, start, &mut log);
                    (ended, String::from_utf8(log).unwrap())
                })
            };
            listening(host);
            Self {
                host: host.clone(),
                audio,
                thread: Some(thread),
            }
        }

        /// Waits for the service to end by itself: how it ended, and
        /// what it had to say for itself.
        pub fn ended(mut self) -> (Result<(), String>, String) {
            let thread = self.thread.take().unwrap();
            eventually("the service to end", || thread.is_finished().then_some(()));
            thread.join().unwrap()
        }
    }

    impl Drop for Serving {
        fn drop(&mut self) {
            self.host.stop();
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Waits until a service listens on `host`.
    pub fn listening(host: &Memory) {
        eventually("the service to listen", || {
            (!matches!(host.dial(), Err(Dial::Nobody))).then_some(())
        });
    }

    /// A window's line to the service on `host`, once it is up.
    pub fn window(host: &Memory) -> Remote {
        let hello = line::hello(Role::Window);
        let mut link = Remote::new(
            host.clone(),
            None,
            hello,
            None,
            Patience::default(),
            nobody(),
        );
        eventually("the line of a window", || link.next_event());
        link
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use deinklang_engine::MeterSnapshot;
    use deinklang_service::attach::Stage;
    use deinklang_service::audio::Scripted;
    use deinklang_service::config::OnClose;
    use deinklang_service::host::memory::Memory;
    use deinklang_service::host::{Listener as _, Stream};
    use deinklang_service::link::Link;
    use deinklang_service::proto::{Event, Request};
    use deinklang_service::wire::{self, FromService, PROTOCOL, Refusal, Refused};
    use deinklang_text::{Language, proof};

    use super::testing::{Serving, eventually, listening, unheard, window};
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
        let ended = headless_on(audio, SHORT, texts, &config, Some(0), &mut out);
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
            headless_with(
                Texts::new(language),
                AudioState::Failed(error.into()),
                false,
            )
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
        let ended = headless_on(audio.clone(), SHORT, texts, &config, None, &mut closed);
        assert_eq!(ended, Ok(()));
        // The meters were only read to forget what had piled up.
        assert_eq!(audio.script().meter_readings, 1);
    }

    fn asked(texts: Texts, host: &Memory) -> (Result<bool, String>, String) {
        let mut out = Vec::new();
        let running = status(texts, host, &mut out);
        (running, String::from_utf8(out).unwrap())
    }

    fn told_to_end(texts: Texts, host: &Memory) -> (Result<(), String>, String) {
        let mut out = Vec::new();
        let ended = quit(texts, host, &mut out);
        (ended, String::from_utf8(out).unwrap())
    }

    #[test]
    fn the_service_runs_until_it_is_asked_to_end_and_says_how_it_is_doing() {
        let process = std::process::id();
        let version = env!("CARGO_PKG_VERSION");
        let english = Texts::new(Language::En);
        let german = Texts::new(Language::De);
        let host = Memory::new();

        // Without a service there is nothing to say, and nothing to end.
        assert_eq!(
            asked(english, &host),
            (Ok(false), "No service is running.\n".into())
        );
        assert_eq!(
            asked(german, &host),
            (Ok(false), "Es läuft kein Dienst.\n".into())
        );
        assert_eq!(
            told_to_end(german, &host),
            (Ok(()), "Es läuft kein Dienst.\n".into())
        );

        let serving = Serving::start(&host, english, Lifetime::Stays);
        let (running, said) = asked(english, &host);
        assert_eq!(running, Ok(true));
        // A service that answers has opened the microphone, once.
        assert_eq!(serving.audio.script().starts, [None]);
        assert_eq!(
            said,
            format!(
                "Service: running (process {process}, version {version})\n\
                 Windows: 0\n\
                 Sound: running, as \"Microphone of a test\"\n\
                 Processing: on\n\
                 Ends: when it is told to (`quit`)\n\
                 Configuration: kept in no file\n"
            )
        );
        assert!(said.is_ascii());

        // A window comes and lets the microphone through as it is.
        let mut window = window(&host);
        window.send(Request::SetBypass(true));
        eventually("the service to hear of it", || {
            serving.audio.script().bypass.then_some(())
        });
        let (running, said) = asked(german, &host);
        assert_eq!(running, Ok(true));
        assert_eq!(
            said,
            format!(
                "Dienst: läuft (Prozess {process}, Version {version})\n\
                 Fenster: 1\n\
                 Ton: läuft, als „Microphone of a test“\n\
                 Bearbeitung: aus, das Mikrofon wird unverändert weitergegeben\n\
                 Endet: wenn er beendet wird (`quit`)\n\
                 Konfiguration: in keiner Datei\n"
            )
        );

        // A second one has no place next to it.
        let start = |lifetime| ServiceStart {
            config: Config::default(),
            path: None,
            lifetime,
        };
        let another = |texts, lifetime| {
            let mut log = Vec::new();
            let ended = service(texts, &host, unheard, start(lifetime), &mut log);
            assert_eq!(log, b"");
            ended
        };
        assert_eq!(
            another(english, Lifetime::Stays),
            Err("the service is already running".into())
        );
        assert_eq!(
            another(german, Lifetime::Stays),
            Err("der Dienst läuft schon".into())
        );
        // One that a window started for itself has nothing to complain
        // about: the window has what it wanted.
        assert_eq!(another(english, Lifetime::WithWindows), Ok(()));

        assert_eq!(
            told_to_end(english, &host),
            (Ok(()), "The service has ended.\n".into())
        );
        assert_eq!(
            serving.ended(),
            (
                Ok(()),
                format!(
                    "The service is running (process {process}).\n\
                     The service ends: it was asked to.\n"
                )
            )
        );
        assert_eq!(asked(english, &host).0, Ok(false));
    }

    #[test]
    fn a_service_that_is_set_to_quit_says_what_ends_it() {
        let english = Texts::new(Language::En);
        let host = Memory::new();
        let start = |lifetime| ServiceStart {
            config: Config {
                on_close: OnClose::Quit,
                ..Config::default()
            },
            path: None,
            lifetime,
        };
        let service_on = |start| Serving::start_from(&host, english, start, AudioState::Running);
        let serving = service_on(start(Lifetime::Stays));
        let (_, said) = asked(english, &host);
        assert_eq!(said.lines().nth(4), Some("Ends: with its last window"));
        // No window started it, and nobody is told that one did.
        let another = start(Lifetime::Stays);
        let refused = service(english, &host, unheard, another, &mut Vec::new());
        assert_eq!(refused, Err("the service is already running".into()));

        // It says why it ends, and it does.
        drop(window(&host));
        let (ended, log) = serving.ended();
        assert_eq!(ended, Ok(()));
        assert_eq!(
            log.lines().last(),
            Some("The service ends: its last window has gone.")
        );
    }

    #[test]
    fn a_service_of_a_window_that_stays_in_the_tray_does_not_say_that_it_ends_with_the_window() {
        let english = Texts::new(Language::En);
        let host = Memory::new();
        // Nothing but a test says yet that there is an icon.
        let serving = {
            let host = host.clone();
            std::thread::spawn(move || {
                let claim = host.claim().unwrap();
                let listener = host.listen(&claim).unwrap();
                let audio = Scripted::new(AudioState::Running);
                let core =
                    Core::new(audio, Config::default(), None).saving_with(host.saving(&claim));
                let mut hub = Hub::new(core, None, Lifetime::WithWindows);
                hub.set_tray(true);
                let (stop, limits) = (Stop::new(), Limits::default());
                serve(hub, listener, claim, &stop, limits, &mut |_| {}).unwrap()
            })
        };
        listening(&host);
        let window = window(&host);
        let (_, said) = asked(english, &host);
        let ends = said.lines().nth(4);
        assert_eq!(ends, Some("Ends: when it is told to (`quit`)"));
        // Nor is somebody who starts another one told so.
        let another = ServiceStart {
            config: Config::default(),
            path: None,
            lifetime: Lifetime::Stays,
        };
        let refused = service(english, &host, unheard, another, &mut Vec::new());
        assert_eq!(refused, Err("the service is already running".into()));
        drop(window);
        told_to_end(english, &host).0.unwrap();
        assert_eq!(serving.join().unwrap(), Ended::Asked);
    }

    /// The audio side where the system processes the microphone itself.
    fn in_place(state: AudioState, name: Option<&str>) -> Scripted {
        let audio = Scripted::new(state);
        {
            let mut script = audio.script();
            script.delivery = Delivery::Direct;
            script.processed = name.map(|name| deinklang_engine::InputDevice {
                id: "{0.0.1}".into(),
                name: name.into(),
            });
        }
        audio
    }

    #[test]
    fn status_says_how_a_microphone_that_is_processed_in_place_is_doing() {
        let sound = |language, state: AudioState| {
            let host = Memory::new();
            let texts = Texts::new(language);
            let microphone = (state != AudioState::NotAttached).then_some("Scarlett 2i2");
            let serving = Serving::start(&host, texts, Lifetime::Stays);
            {
                let theirs = in_place(state, microphone);
                let mut script = serving.audio.script();
                let theirs = theirs.script();
                script.state = theirs.state.clone();
                script.delivery = theirs.delivery.clone();
                script.processed = theirs.processed.clone();
            }
            let line = eventually("the service to notice", || {
                let (running, said) = asked(texts, &host);
                assert_eq!(running, Ok(true));
                let line = said
                    .lines()
                    .find(|line| line.starts_with("Sound:") || line.starts_with("Ton:"))
                    .unwrap()
                    .to_owned();
                (!line.contains(Scripted::MICROPHONE)).then_some(line)
            });
            told_to_end(texts, &host).0.unwrap();
            serving.ended().0.unwrap();
            line
        };
        let wrong_rate = || AudioState::Failed(ProcessorTrouble::WrongRate(384_000).into());
        let both = |state: fn() -> AudioState| {
            Language::ALL.map(|language| (language, sound(language, state())))
        };
        for (language, line) in both(|| AudioState::Running) {
            let expected = match language {
                Language::En => "Sound: running, on \"Scarlett 2i2\"",
                Language::De => "Ton: läuft, mit „Scarlett 2i2“",
            };
            assert_eq!(line, expected);
        }
        for (language, line) in both(|| AudioState::Ready) {
            let expected = match language {
                Language::En => "Sound: ready, on \"Scarlett 2i2\"; no other program is recording",
                Language::De => {
                    "Ton: bereit, mit „Scarlett 2i2“; gerade nimmt kein anderes Programm auf"
                }
            };
            assert_eq!(line, expected);
        }
        for (language, line) in both(|| AudioState::SettingUp(Stage::Testing)) {
            let expected = match language {
                Language::En => "Sound: a setup is at work on the microphone",
                Language::De => "Ton: ein Setup arbeitet gerade am Mikrofon",
            };
            assert_eq!(line, expected);
        }
        for (language, line) in both(|| AudioState::NotAttached) {
            let reason = not_set_up(Texts::new(language));
            assert!(line.ends_with(&format!("({reason})")), "{line}");
        }
        // With spaces that every terminal and every script knows.
        assert_eq!(
            sound(Language::En, wrong_rate()),
            "Sound: The microphone runs at 384 kHz, which Deinklang cannot process; \
             choose 48 kHz in Windows' sound settings"
        );
    }

    #[test]
    fn headless_says_that_the_microphone_itself_is_processed_or_why_not() {
        let run = |language, state| {
            let texts = Texts::new(language);
            let mut out = Vec::new();
            let audio = in_place(state, None);
            let config = Config::default();
            let ended = headless_on(audio.clone(), SHORT, texts, &config, Some(0), &mut out);
            // However it ends, nobody has asked for the original.
            assert_eq!(audio.script().leavings, [Leaving::SessionEnds]);
            (String::from_utf8(out).unwrap(), ended)
        };
        for state in [AudioState::Running, AudioState::Ready] {
            let (said, ended) = run(Language::En, state.clone());
            assert_eq!(ended, Ok(()));
            assert!(said.starts_with("Running. The microphone itself"), "{said}");
            let (said, _) = run(Language::De, state);
            assert!(said.starts_with("Läuft. Bearbeitet wird"), "{said}");
        }
        assert_eq!(
            run(Language::En, AudioState::NotAttached),
            (
                String::new(),
                Err(
                    "no microphone is set up yet; \"deinklang-apo-setup install\" does that".into()
                )
            )
        );
        let not_running = AudioState::Failed(ProcessorTrouble::NotRunning.into());
        assert_eq!(
            run(Language::De, not_running).1,
            Err(
                "Windows führt Deinklang an diesem Mikrofon nicht aus; andere hören dich \
                 unbearbeitet. Führe deinklang-apo-setup install aus: Das prüft und \
                 repariert es"
                    .into()
            )
        );
    }

    #[test]
    fn headless_goes_on_while_only_one_program_goes_without_the_processing() {
        let texts = Texts::new(Language::En);
        let audio = in_place(AudioState::Failed(ProcessorTrouble::Faulted.into()), None);
        let config = Config::default();
        let said = processor(
            texts,
            &ProcessorTrouble::Faulted,
            &Core::new(audio.clone(), config.clone(), None).status(),
        );
        let mut out = Vec::new();
        let ended = headless_on(audio.clone(), SHORT, texts, &config, Some(0), &mut out);
        assert_eq!(ended, Ok(()));
        // Said once, although it was there at every look.
        let out = String::from_utf8(out).unwrap();
        assert_eq!(out.matches(&said).count(), 1, "{out}");
        assert!(out.contains("Running. The microphone itself"), "{out}");

        // And it ends where nobody reads that.
        let (reader, mut closed) = std::io::pipe().unwrap();
        drop(reader);
        let audio = in_place(AudioState::Failed(ProcessorTrouble::Faulted.into()), None);
        let ended = headless_on(audio.clone(), SHORT, texts, &config, None, &mut closed);
        assert_eq!(ended, Ok(()));
        assert_eq!(audio.script().meter_readings, 1);
    }

    #[test]
    fn english_on_the_command_line_needs_nothing_but_ascii() {
        let texts = Texts::new(Language::En);
        let status = in_place(AudioState::Ready, None);
        let core = Core::new(status, Config::default(), None);
        for (name, trouble) in explain::processor_troubles() {
            let said = processor(texts, &trouble, &core.status());
            assert!(said.is_ascii(), "{name}: {said}");
        }
        assert!(not_set_up(texts).is_ascii());
    }

    /// The host of the tests, which notes how often a service on it has
    /// cut itself loose from whoever started it.
    struct Noting {
        host: Memory,
        cut_loose: std::sync::atomic::AtomicUsize,
    }

    impl Host for Noting {
        type Claim = <Memory as Host>::Claim;
        type Listener = <Memory as Host>::Listener;
        type Dialer = Memory;

        fn claim(&self) -> Result<Self::Claim, Fault> {
            self.host.claim()
        }

        fn listen(&self, claim: &Self::Claim) -> Result<Self::Listener, Fault> {
            self.host.listen(claim)
        }

        fn dialer(&self) -> Result<Memory, Fault> {
            self.host.dialer()
        }

        fn on_stop(&self, tell: Box<dyn Fn() + Send + Sync>) -> Result<(), Fault> {
            self.host.on_stop(tell)
        }

        fn detach(&self) {
            self.cut_loose
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn only_the_service_of_a_window_cuts_itself_loose_from_whoever_started_it() {
        // A window's service must not end with the terminal the window
        // was started from; one that was started in a terminal is that
        // terminal's to end, with Ctrl+C.
        for (lifetime, times) in [(Lifetime::WithWindows, 1), (Lifetime::Stays, 0)] {
            let host = Noting {
                host: Memory::new(),
                cut_loose: std::sync::atomic::AtomicUsize::new(0),
            };
            let start = ServiceStart {
                config: Config::default(),
                path: None,
                lifetime,
            };
            // Asked to end before it starts: it listens, and ends in
            // order at once.
            let stopping = host.host.clone();
            let audio = || {
                stopping.stop();
                unheard()
            };
            let mut log = Vec::new();
            let texts = Texts::new(Language::En);
            assert_eq!(service(texts, &host, audio, start, &mut log), Ok(()));
            let cut_loose = host.cut_loose.load(std::sync::atomic::Ordering::SeqCst);
            assert_eq!(cut_loose, times, "{lifetime:?}");
            // One that finds another in its place cuts nothing loose.
            let _other = host.claim().unwrap();
            let start = ServiceStart {
                config: Config::default(),
                path: None,
                lifetime,
            };
            let _ = service(texts, &host, unheard, start, &mut log);
            let cut_loose = host.cut_loose.load(std::sync::atomic::Ordering::SeqCst);
            assert_eq!(cut_loose, times, "{lifetime:?}");
        }
    }

    #[test]
    fn the_service_of_a_window_says_so_and_ends_with_its_last_window() {
        let process = std::process::id();
        let german = Texts::new(Language::De);
        let english = Texts::new(Language::En);
        let host = Memory::new();
        let path = PathBuf::from("/somewhere/config.toml");
        let gone = deinklang_engine::Error::Backend("PipeWire: refused".into());
        let serving = Serving::start_with(
            &host,
            german,
            Lifetime::WithWindows,
            Some(path),
            AudioState::Failed(gone.into()),
        );
        let window = window(&host);
        let (running, said) = asked(english, &host);
        assert_eq!(running, Ok(true));
        let said: Vec<&str> = said.lines().collect();
        assert_eq!(
            said[1..],
            [
                "Windows: 1",
                "Sound: none (PipeWire: refused)",
                "Processing: on",
                "Ends: with its last window",
                "Configuration: /somewhere/config.toml",
            ]
        );
        let (_, said) = asked(german, &host);
        assert_eq!(said.lines().nth(2), Some("Ton: keiner (PipeWire: refused)"));
        assert_eq!(said.lines().nth(4), Some("Endet: mit dem letzten Fenster"));

        // Somebody who starts a service by hand is told whose this is.
        let start = ServiceStart {
            config: Config::default(),
            path: None,
            lifetime: Lifetime::Stays,
        };
        let refused = service(english, &host, unheard, start, &mut Vec::new());
        assert_eq!(
            refused,
            Err(
                "the service is already running; a window started it, and it ends with \
                 its last window (`quit` ends it now)"
                    .into()
            )
        );

        drop(window);
        assert_eq!(
            serving.ended(),
            (
                Ok(()),
                format!(
                    "Der Dienst läuft (Prozess {process}).\n\
                     Der Dienst endet: Sein letztes Fenster ist zu.\n"
                )
            )
        );
    }

    #[test]
    fn a_service_that_is_told_to_end_by_the_system_says_so_and_what_went_wrong_before() {
        let english = Texts::new(Language::En);
        let host = Memory::new();
        // A file where the directory of the configuration should be.
        let id = deinklang_engine::identity::ID;
        let blocker = std::env::temp_dir().join(format!("{id}-cli-{}-blocker", std::process::id()));
        std::fs::write(&blocker, "").unwrap();
        let path = blocker.join("config.toml");
        let state = AudioState::Connecting;
        let serving =
            Serving::start_with(&host, english, Lifetime::Stays, Some(path.clone()), state);
        let (_, said) = asked(english, &host);
        assert_eq!(
            said.lines().nth(2),
            Some("Sound: connecting to the audio system")
        );
        assert_eq!(
            asked(Texts::new(Language::De), &host).1.lines().nth(2),
            Some("Ton: verbindet sich mit dem Audiosystem")
        );

        let mut window = window(&host);
        let mut config = Config::default();
        config.macros.warmth = 0.7;
        window.send(Request::SetConfig(Box::new(config)));
        eventually("the problem with saving", || {
            matches!(window.next_event()?, Event::Notice(Some(_))).then_some(())
        });
        // The way is clear again: at its end the service writes what it
        // could not, and has nothing more to say about it.
        std::fs::remove_file(&blocker).unwrap();
        host.stop();
        let (ended, log) = serving.ended();
        assert_eq!(ended, Ok(()));
        let log: Vec<&str> = log.lines().collect();
        assert_eq!(log.len(), 3, "{log:?}");
        let reason = format!("Could not save the settings: {}: ", blocker.display());
        assert!(log[1].starts_with(&reason), "{log:?}");
        assert_eq!(log[2], "The service ends: it received a signal.");
        assert!(path.exists());
        std::fs::remove_dir_all(&blocker).unwrap();

        // What a system says when it has no thread for the service.
        let none = std::io::Error::other("Resource temporarily unavailable");
        assert_eq!(
            refused(english, &none),
            "the service could not be started: Resource temporarily unavailable"
        );
        assert_eq!(
            refused(Texts::new(Language::De), &none),
            "der Dienst ließ sich nicht starten: Resource temporarily unavailable"
        );
    }

    #[test]
    fn status_stops_when_nobody_reads() {
        let host = Memory::new();
        let _serving = Serving::start(&host, Texts::new(Language::En), Lifetime::Stays);
        // An output whose other end is closed.
        let (reader, mut closed) = std::io::pipe().unwrap();
        drop(reader);
        let running = status(Texts::new(Language::En), &host, &mut closed);
        assert_eq!(running, Ok(true));
    }

    /// A place that cannot be looked at is said to be that, by whoever
    /// asks about the service in it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_place_that_cannot_be_looked_at_is_named() {
        use deinklang_service::host::linux::Linux;

        let id = deinklang_engine::identity::ID;
        let missing = std::env::temp_dir().join(format!("{id}-cli-{}-missing", std::process::id()));
        let host = Linux::at(missing.join(id));
        for language in Language::ALL {
            let texts = Texts::new(language);
            let mut said = Vec::new();
            let complaint = status(texts, &host, &mut said).unwrap_err();
            assert!(
                complaint.starts_with(&format!("{}: ", missing.display())),
                "{complaint}"
            );
            assert_eq!(quit(texts, &host, &mut said), Err(complaint));
            assert!(said.is_empty());
        }
        assert!(!missing.exists());
    }

    #[test]
    fn what_cannot_be_talked_to_is_said_to_be_there() {
        let english = Texts::new(Language::En);
        let german = Texts::new(Language::De);

        // Something of another version: it is there, and that is all
        // that can be said of it.
        let other = |host: &Memory| {
            let claim = host.claim().unwrap();
            let listener = host.listen(&claim).unwrap();
            std::thread::spawn(move || {
                let mut client = listener.accept().unwrap().split().unwrap();
                let refused = FromService::Refused(Refused {
                    reason: Refusal::Protocol,
                    protocol: PROTOCOL + 1,
                    program: "9.9.9".into(),
                    process: 4711,
                    lifetime: Lifetime::Stays,
                    config_file: None,
                });
                client
                    .writer
                    .write_all(&wire::encode_service(&refused))
                    .unwrap();
                // Until the client has made up its mind and gone.
                let _ = client.reader.read(&mut [0; 1024]);
                drop((listener, claim));
            })
        };
        for (texts, line) in [
            (
                english,
                "Service: running in another version (process 4711, version 9.9.9)\n",
            ),
            (
                german,
                "Dienst: läuft in einer anderen Version (Prozess 4711, Version 9.9.9)\n",
            ),
        ] {
            let host = Memory::new();
            let service = other(&host);
            assert_eq!(asked(texts, &host), (Ok(true), line.into()));
            service.join().unwrap();
        }

        // Something that is not the user's.
        let host = Memory::new();
        host.listen_as_a_stranger();
        let _serving = Serving::start(&host, english, Lifetime::Stays);
        let strange = "what listens in the place of the service is not yours";
        assert_eq!(asked(english, &host), (Err(strange.into()), String::new()));
        assert_eq!(
            told_to_end(english, &host),
            (Err(strange.into()), String::new())
        );
        assert_eq!(
            told_to_end(german, &host).0,
            Err("an der Stelle des Dienstes lauscht etwas, das nicht dir gehört".into())
        );
    }

    #[test]
    fn everything_the_commands_print_comes_from_the_message_tables() {
        for language in Language::ALL {
            let texts = Texts::proof(language);
            // Names and identifiers of microphones are theirs, not ours.
            let listed = printed(|out| list(texts, &[], out));
            assert_eq!(proof::stray(&listed), None, "{listed}");

            // What the service and those who ask about it say. The
            // name of the virtual microphone, the version and the file
            // are handed in.
            let host = Memory::new();
            let path = PathBuf::from("/somewhere/config.toml");
            let state = AudioState::Running;
            let serving = Serving::start_with(&host, texts, Lifetime::Stays, Some(path), state);
            let theirs = [
                Scripted::MICROPHONE,
                env!("CARGO_PKG_VERSION"),
                "/somewhere/config.toml",
            ];
            let (_, said) = asked(texts, &host);
            assert_eq!(said.lines().count(), 6);
            for line in said.lines() {
                assert_eq!(proof::stray_besides(line, &theirs), None, "{line}");
            }
            assert!(proof::stray(&said).is_some(), "{said}");
            let (_, said) = told_to_end(texts, &host);
            assert_eq!(proof::stray(&said), None, "{said}");
            let (_, log) = serving.ended();
            assert_eq!(log.lines().count(), 2);
            assert_eq!(proof::stray(&log), None, "{log}");
            for said in [asked(texts, &host).1, told_to_end(texts, &host).1] {
                assert_eq!(proof::stray(&said), None, "{said}");
            }

            let (speaking, _) = headless_with(texts, AudioState::Running, true);
            let (waiting, _) = headless_with(texts, AudioState::Running, false);
            assert_ne!(speaking, waiting);
            // The name of the virtual microphone is handed in: it is what
            // the voice chat lists, in the language of the system.
            for line in speaking.lines().chain(waiting.lines()) {
                let stray = proof::stray_besides(line, &[Scripted::MICROPHONE]);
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
