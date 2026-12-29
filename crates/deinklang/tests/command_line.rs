//! The built program as a user meets it on the command line: arguments,
//! exit codes, messages and files.
//!
//! Nothing here may reach a sound system or open a window. Every program is
//! started with an empty environment in which all places it looks at are
//! private and empty (see [`Sandbox::program`]). That environment asks for
//! no language it speaks either, whatever the machine the tests run on
//! does: the program speaks English unless a test says otherwise.

use std::f32::consts::TAU;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

const RATE: u32 = 48_000;

/// How the program is told that its user wants German: as a German desktop
/// says it on Linux, and on Windows, which goes by no variable, in the
/// place of what Windows would answer.
const GERMAN: (&str, &str) = if cfg!(windows) {
    (SYSTEM_LANGUAGES, "de-DE,en-US")
} else {
    ("LANG", "de_DE.UTF-8")
};

/// The variable that takes the place of what the system says.
const SYSTEM_LANGUAGES: &str = "DEINKLANG_SYSTEM_LANGUAGES";

/// What `--input` gets on Windows, where the setup chooses the microphone,
/// whatever it is given.
const NO_INPUT: &str = "--input has no effect on this system: \"deinklang-apo-setup install\" \
                        chooses the microphone that is processed\n";
const NO_INPUT_IN_GERMAN: &str = "--input wirkt auf diesem System nicht: Welches Mikrofon \
                                  bearbeitet wird, legt „deinklang-apo-setup install“ fest\n";

/// Where the program looks for its configuration in a [`Sandbox`].
const CONFIG: &str = if cfg!(windows) {
    "config/deinklang/config/config.toml"
} else {
    "config/deinklang/config.toml"
};

/// A configuration in which no stage is on, so that only the input gain
/// changes the level.
const NOTHING_ON: &str = "\
expert = true
[settings]
highpass.enabled = false
denoise.enabled = false
gate.enabled = false
eq.enabled = false
compressor.enabled = false
deesser.enabled = false
limiter.enabled = false
";

/// [`NOTHING_ON`] with an input gain, which shows in the result which
/// configuration was used.
fn only_gain(db: f32) -> String {
    format!("{NOTHING_ON}input_gain_db = {db:.1}\n")
}

/// A directory of its own for one test, removed at the end.
struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("command-line-{}-{count}", std::process::id()));
        for directory in ["home", "config", "runtime"] {
            std::fs::create_dir_all(root.join(directory)).unwrap();
        }
        Self(root)
    }

    fn path(&self, name: &str) -> PathBuf {
        // Part by part, so that it reads the way the system writes paths.
        name.split('/')
            .fold(self.0.clone(), |path, part| path.join(part))
    }

    /// Writes a text file, with the directories it needs.
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    /// The program, cut off from the session the tests run in: no display,
    /// no D-Bus, and a runtime directory without a PipeWire socket.
    fn program(&self) -> Command {
        let mut program = Command::new(env!("CARGO_BIN_EXE_deinklang"));
        program.env_clear();
        // What the coverage measurement and the dynamic linker need.
        for name in ["LLVM_PROFILE_FILE", "LD_LIBRARY_PATH"] {
            if let Some(value) = std::env::var_os(name) {
                program.env(name, value);
            }
        }
        let no_bus = format!("unix:path={}", self.path("runtime/no-bus").display());
        program
            .current_dir(&self.0)
            .env("HOME", self.path("home"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_RUNTIME_DIR", self.path("runtime"))
            .env("PIPEWIRE_RUNTIME_DIR", self.path("runtime"))
            // An absolute name, because any other is also looked for in
            // /run/pipewire, where a system-wide server listens.
            .env("PIPEWIRE_REMOTE", self.path("runtime/no-pipewire"))
            // The library has a log of its own on the error output. What it
            // says there depends on what of PipeWire is installed.
            .env("PIPEWIRE_DEBUG", "0")
            .env("DBUS_SESSION_BUS_ADDRESS", &no_bus)
            .env("DBUS_SYSTEM_BUS_ADDRESS", &no_bus);
        if cfg!(windows) {
            program
                .env("APPDATA", self.path("config"))
                .env("LOCALAPPDATA", self.path("state"))
                .env(SYSTEM_LANGUAGES, "en-US");
            // Libraries of the system look for their parts through this.
            if let Some(system) = std::env::var_os("SystemRoot") {
                program.env("SystemRoot", system);
            }
        }
        program
    }

    fn run<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Output {
        self.program().args(arguments).output().unwrap()
    }

    /// Runs the program on a system that is set to German.
    fn run_in_german<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Output {
        self.program()
            .env(GERMAN.0, GERMAN.1)
            .args(arguments)
            .output()
            .unwrap()
    }

    /// Runs `input` through the chain, with `options` in front of the
    /// command, and returns the result.
    fn process(&self, options: &[&str], input: &[f32]) -> Vec<f32> {
        write_wav(&self.path("in.wav"), input);
        let arguments = [options, &["process", "in.wav", "out.wav"]].concat();
        succeeded(&self.run(&arguments));
        read_wav(&self.path("out.wav"))
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Checks for success without a word on the error output.
#[track_caller]
fn succeeded(output: &Output) {
    assert_eq!(stderr(output), "");
    assert_eq!(output.status.code(), Some(0));
}

/// Checks for a failure that is reported the way every failure is, and
/// returns the message.
#[track_caller]
fn failed(output: &Output) -> String {
    let text = stderr(output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert_eq!(stdout(output), "");
    text.strip_prefix("deinklang: ")
        .unwrap_or_else(|| panic!("{text:?} does not say who is speaking"))
        .to_owned()
}

const MONO: WavSpec = WavSpec {
    channels: 1,
    sample_rate: RATE,
    bits_per_sample: 32,
    sample_format: SampleFormat::Float,
};

fn write_wav(path: &Path, samples: &[f32]) {
    write_wav_at(RATE, path, samples);
}

fn write_wav_at(sample_rate: u32, path: &Path, samples: &[f32]) {
    let spec = WavSpec {
        sample_rate,
        ..MONO
    };
    let mut writer = WavWriter::create(path, spec).unwrap();
    for &sample in samples {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
}

/// Reads a result, which is always in the same format.
fn read_wav(path: &Path) -> Vec<f32> {
    read_wav_at(RATE, path)
}

/// Reads a result that has to have the rate of its recording.
fn read_wav_at(sample_rate: u32, path: &Path) -> Vec<f32> {
    let reader = WavReader::open(path).unwrap();
    let spec = WavSpec {
        sample_rate,
        ..MONO
    };
    assert_eq!(reader.spec(), spec);
    reader.into_samples().map(Result::unwrap).collect()
}

fn tone(amplitude: f32, len: usize) -> Vec<f32> {
    (0..len)
        .map(|n| amplitude * (TAU * 440.0 * n as f32 / RATE as f32).sin())
        .collect()
}

fn hiss(amplitude: f32, len: usize) -> Vec<f32> {
    let mut state = 7_u32;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            amplitude * ((state as f32 / u32::MAX as f32) * 2.0 - 1.0)
        })
        .collect()
}

/// What a fan sounds like: noise with most of its energy in the lows.
fn fan(len: usize) -> Vec<f32> {
    let mut lows = [0.0; 2];
    hiss(0.1, len)
        .into_iter()
        .map(|x| {
            lows[0] += 0.05 * (x - lows[0]);
            lows[1] += 0.05 * (lows[0] - lows[1]);
            lows[1]
        })
        .collect()
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |peak, x| peak.max(x.abs()))
}

fn largest_difference(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .fold(0.0, |most, (x, y)| most.max((x - y).abs()))
}

/// How much louder `after` is than `before` in dB, once the start is over.
fn gain_db(before: &[f32], after: &[f32]) -> f32 {
    assert_eq!(before.len(), after.len());
    let power = |samples: &[f32]| -> f32 {
        let settled = &samples[samples.len() / 2..];
        settled.iter().map(|x| x * x).sum::<f32>() / settled.len() as f32
    };
    10.0 * (power(after) / power(before)).log10()
}

#[track_caller]
fn assert_close(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} instead of {expected}"
    );
}

#[test]
fn help_names_every_command_and_option() {
    let sandbox = Sandbox::new();
    // Help wins over whatever else is there, a broken configuration included.
    sandbox.write(CONFIG, "macros = 3");
    let help = sandbox.run(&["--help"]);
    succeeded(&help);
    let text = stdout(&help);
    assert!(text.starts_with("Usage: deinklang [COMMAND]\n"), "{text}");
    for word in [
        "devices",
        "headless [--seconds N]",
        "process IN.wav OUT.wav",
        "--config FILE",
        "--help",
    ] {
        assert!(text.contains(word), "{word} is missing in {text}");
    }
    // On Windows it is refused.
    assert_eq!(text.contains("--input ID"), !cfg!(windows), "{text}");
    for arguments in [&["-h"][..], &["process", "in.wav", "--help"]] {
        let same = sandbox.run(arguments);
        succeeded(&same);
        assert_eq!(stdout(&same), text);
    }
}

#[test]
fn help_that_nobody_reads_is_not_an_error() {
    let sandbox = Sandbox::new();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = sandbox
        .program()
        .arg("--help")
        .stdout(writer)
        .output()
        .unwrap();
    succeeded(&output);
}

#[test]
fn arguments_that_make_no_sense_are_explained() {
    let sandbox = Sandbox::new();
    let usage = stdout(&sandbox.run(&["--help"]));
    for (arguments, message) in [
        (&["--loud"][..], "unknown option --loud"),
        (&["process", "a.wav", "-x", "b.wav"], "unknown option -x"),
        (&["--input"], "--input needs a value"),
        (&["devices", "--config"], "--config needs a value"),
        (&["headless", "--seconds"], "--seconds needs a value"),
        (
            &["headless", "--seconds", "soon"],
            "--seconds needs a whole number",
        ),
        (
            &["headless", "--seconds", "-1"],
            "--seconds needs a whole number",
        ),
        (&["dance"], "unknown command dance"),
        // Whatever follows it.
        (&["dance", "in.wav", "out.wav"], "unknown command dance"),
    ] {
        let text = failed(&sandbox.run(arguments));
        assert_eq!(text.trim_end(), format!("{message}\n\n{usage}").trim_end());
    }
}

#[test]
fn a_command_with_too_few_or_too_many_names_says_so_and_does_nothing() {
    let sandbox = Sandbox::new();
    write_wav(&sandbox.path("in.wav"), &tone(0.1, 480));
    let usage = stdout(&sandbox.run(&["--help"]));
    let two_files = "process needs two files: IN.wav and OUT.wav";
    for (arguments, message) in [
        (&["process"][..], two_files),
        (&["process", "in.wav"], two_files),
        (&["process", "in.wav", "out.wav", "more.wav"], two_files),
        (&["devices", "all"], "unexpected argument all"),
        (&["headless", "now", "then"], "unexpected argument now"),
    ] {
        let text = failed(&sandbox.run(arguments));
        assert_eq!(
            text.trim_end(),
            format!("{message}\n\n{usage}").trim_end(),
            "{arguments:?}"
        );
    }
    assert!(!sandbox.path("out.wav").exists());
}

#[test]
fn the_noise_of_a_fan_is_turned_down() {
    let sandbox = Sandbox::new();
    let input = fan(2 * RATE as usize);
    let everything = gain_db(&input, &sandbox.process(&[], &input));
    assert!(everything < -8.0, "{everything} dB");

    // It is the noise suppression that does it, not just any processing.
    sandbox.write("without.toml", "[macros]\ndenoise = 0.0\n");
    let without = gain_db(
        &input,
        &sandbox.process(&["--config", "without.toml"], &input),
    );
    assert!(without > 0.0, "{without} dB");
}

#[test]
fn a_loud_tone_is_limited() {
    let sandbox = Sandbox::new();
    let input = tone(0.9, RATE as usize);
    sandbox.write("loud.toml", &only_gain(12.0));
    let loud = sandbox.process(&["--config", "loud.toml"], &input);
    assert_close(peak(&loud), 3.58, 0.05);

    let limited = only_gain(12.0).replace("limiter.enabled = false", "limiter.enabled = true");
    sandbox.write("limited.toml", &limited);
    let limited = sandbox.process(&["--config", "limited.toml"], &input);
    // Up to the ceiling of -1 dBFS and no further.
    assert!(peak(&limited) <= 0.8913, "{}", peak(&limited));
    assert_close(peak(&limited[RATE as usize / 2..]), 0.89, 0.02);
}

#[test]
fn the_result_lines_up_with_the_original() {
    let sandbox = Sandbox::new();
    // The two stages that delay the signal, set so that they do nothing
    // else.
    let delaying = NOTHING_ON
        .replace(
            "denoise.enabled = false",
            "denoise = { enabled = true, reduction_db = 0.0 }",
        )
        .replace("limiter.enabled = false", "limiter.enabled = true");
    sandbox.write("delaying.toml", &delaying);

    sandbox.write("plain.toml", NOTHING_ON);

    // Silence with a tone in the middle and another one up to the very end.
    let mut input = vec![0.0; 24_000];
    input[9_600..12_000].copy_from_slice(&tone(0.3, 2_400));
    input[21_600..].copy_from_slice(&tone(0.3, 2_400));
    let plain = sandbox.process(&["--config", "plain.toml"], &input);
    let delayed = sandbox.process(&["--config", "delaying.toml"], &input);

    // Without a delay the sound starts at the very sample it starts at in
    // the original. The filters that split the bands shift its phase a
    // little, so the samples themselves are not those of the original ...
    let start = |samples: &[f32]| samples.iter().position(|&x| x != 0.0);
    assert_eq!(plain.len(), input.len());
    assert_eq!(start(&plain), start(&input));
    // ... but with a delay they are the same as without one, to the end.
    assert_eq!(delayed.len(), input.len());
    assert!(largest_difference(&delayed, &plain) < 1e-4);
    assert_close(peak(&delayed[23_800..]), 0.3, 0.01);
}

#[test]
fn every_common_sample_format_is_read_as_the_same_signal() {
    let sandbox = Sandbox::new();
    sandbox.write(CONFIG, NOTHING_ON);
    let signal = tone(0.5, 24_000);
    let expected = sandbox.process(&[], &signal);
    // As close as the steps of the format allow.
    for (bits_per_sample, tolerance) in [(8, 0.01), (16, 1e-4), (24, 1e-6), (32, 1e-6)] {
        let spec = WavSpec {
            bits_per_sample,
            sample_format: SampleFormat::Int,
            ..MONO
        };
        let full_scale = (1_i64 << (bits_per_sample - 1)) as f64;
        let mut writer = WavWriter::create(sandbox.path("in.wav"), spec).unwrap();
        for &sample in &signal {
            let sample = (f64::from(sample) * full_scale).round() as i32;
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();

        succeeded(&sandbox.run(&["process", "in.wav", "out.wav"]));
        let output = read_wav(&sandbox.path("out.wav"));
        let difference = largest_difference(&output, &expected);
        assert!(
            difference < tolerance,
            "{bits_per_sample} bit: {difference}"
        );
    }
}

#[test]
fn several_channels_become_their_average() {
    let sandbox = Sandbox::new();
    sandbox.write(CONFIG, NOTHING_ON);
    let spec = WavSpec {
        channels: 2,
        ..MONO
    };
    let mut writer = WavWriter::create(sandbox.path("in.wav"), spec).unwrap();
    for (left, right) in tone(0.6, 24_000).into_iter().zip(tone(0.2, 24_000)) {
        writer.write_sample(left).unwrap();
        writer.write_sample(right).unwrap();
    }
    writer.finalize().unwrap();

    succeeded(&sandbox.run(&["process", "in.wav", "out.wav"]));
    let output = read_wav(&sandbox.path("out.wav"));
    let expected = sandbox.process(&[], &tone(0.4, 24_000));
    assert!(largest_difference(&output, &expected) < 1e-4);
}

#[test]
fn an_empty_recording_gives_an_empty_result() {
    let sandbox = Sandbox::new();
    assert!(sandbox.process(&[], &[]).is_empty());
}

/// Something the noise suppression's network takes for a voice: syllables
/// of a fifth of a second, harmonics of a pitch that glides under two
/// formants that change from one to the next, a pause after every fifth.
fn talking(amplitude: f32, seconds: usize) -> Vec<f32> {
    let rate = RATE as f32;
    let mut samples = vec![0.0; seconds * RATE as usize];
    let mut phases = [0.0_f32; 30];
    let syllable = RATE as usize / 5;
    for (n, sample) in samples.iter_mut().enumerate() {
        let (index, within) = (n / syllable, (n % syllable) as f32 / syllable as f32);
        if index % 7 >= 5 || within > 0.8 {
            continue;
        }
        let envelope = (within / 0.1).min(1.0) * ((0.8 - within) / 0.25).min(1.0);
        let pitch = 110.0 + 7.0 * (index % 5) as f32 + 12.0 * within;
        let formants = [
            400.0 + 90.0 * (index % 4) as f32,
            1_100.0 + 300.0 * (index % 3) as f32,
        ];
        for (harmonic, phase) in phases.iter_mut().enumerate() {
            let hz = pitch * (harmonic + 1) as f32;
            *phase = (*phase + TAU * hz / rate) % TAU;
            let near = |formant: f32, width: f32| (-((hz - formant) / width).powi(2)).exp();
            let level = 0.25 / (harmonic + 1) as f32
                + 0.8 * near(formants[0], 180.0)
                + 0.35 * near(formants[1], 300.0);
            *sample += amplitude * envelope * level * phase.sin();
        }
    }
    samples
}

/// The leveller is a stage of the configuration like every other, and off
/// unless the file turns it up.
#[test]
fn a_voice_from_further_away_is_turned_up_when_the_configuration_says_so() {
    let sandbox = Sandbox::new();
    // A voice some 13 dB under the level calibration aims for, and
    // nothing else in the chain. The network listens although the noise
    // suppression is off.
    let voice = talking(0.012, 8);
    sandbox.write("off.toml", NOTHING_ON);
    sandbox.write("on.toml", &format!("{NOTHING_ON}leveller.enabled = true\n"));
    sandbox.write(
        "limited.toml",
        &format!("{NOTHING_ON}leveller = {{ enabled = true, max_gain_db = 6.0, bass_db = 0.0 }}\n"),
    );
    let last = voice.len() - 2 * RATE as usize..voice.len();
    let gain = |config: &str| {
        let output = sandbox.process(&["--config", config], &voice);
        assert_eq!(output.len(), voice.len());
        gain_db(&voice[last.clone()], &output[last.clone()])
    };
    // (Switched off, the chain changes the phase and nothing else.)
    let (off, on, limited) = (gain("off.toml"), gain("on.toml"), gain("limited.toml"));
    assert_close(off, 0.0, 0.05);
    assert!((9.0..15.5).contains(&on), "{on} dB");
    assert_close(limited, 6.0, 0.2);

    // In the simple view it is a control among the others: the limit,
    // and off at zero. Its switch alone switches nothing on, and switches
    // it off like every stage.
    sandbox.write("default.toml", "");
    let default = sandbox.process(&["--config", "default.toml"], &voice);
    let lifted = |name: &str, config: &str| {
        sandbox.write(name, config);
        let output = sandbox.process(&["--config", name], &voice);
        gain_db(&default[last.clone()], &output[last.clone()])
    };
    let simple = lifted("simple.toml", "[macros]\nlevelling_db = 15.0\n");
    assert!(simple > 2.0, "{simple} dB");
    let less = lifted("less.toml", "[macros]\nlevelling_db = 4.0\n");
    assert!(
        less > 0.5 && less < simple - 1.0,
        "{less} dB of {simple} dB"
    );
    for (name, nothing) in [
        ("switch.toml", "[stages]\nleveller = true\n"),
        ("zero.toml", "[macros]\nlevelling_db = 0.0\n"),
        (
            "switched-off.toml",
            "[macros]\nlevelling_db = 15.0\n[stages]\nleveller = false\n",
        ),
    ] {
        assert_eq!(lifted(name, nothing), 0.0, "{name}");
    }
}

/// The rates a recording can have besides 48 kHz.
const OTHER_RATES: [u32; 12] = [
    8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 88_200, 96_000, 176_400, 192_000,
];

#[test]
fn a_recording_at_another_rate_comes_back_at_that_rate_and_lines_up() {
    let sandbox = Sandbox::new();
    // As in `the_result_lines_up_with_the_original`: the two stages that
    // delay the signal, set so that they do nothing else. The delay is
    // another number of samples at every rate.
    let delaying = NOTHING_ON
        .replace(
            "denoise.enabled = false",
            "denoise = { enabled = true, reduction_db = 0.0 }",
        )
        .replace("limiter.enabled = false", "limiter.enabled = true");
    sandbox.write("delaying.toml", &delaying);
    sandbox.write("plain.toml", NOTHING_ON);

    for rate in OTHER_RATES {
        // Half a second of silence with a tone in the middle and another
        // one up to the very end.
        let twentieth = rate as usize / 20;
        let tone: Vec<f32> = (0..twentieth)
            .map(|n| 0.3 * (TAU * 440.0 * n as f32 / rate as f32).sin())
            .collect();
        let mut input = vec![0.0; 10 * twentieth];
        input[4 * twentieth..5 * twentieth].copy_from_slice(&tone);
        input[9 * twentieth..].copy_from_slice(&tone);
        let process = |config: &str| {
            write_wav_at(rate, &sandbox.path("in.wav"), &input);
            succeeded(&sandbox.run(&["--config", config, "process", "in.wav", "out.wav"]));
            read_wav_at(rate, &sandbox.path("out.wav"))
        };
        let plain = process("plain.toml");
        let delayed = process("delaying.toml");

        let start = |samples: &[f32]| samples.iter().position(|&x| x != 0.0);
        assert_eq!(plain.len(), input.len(), "{rate} Hz");
        assert_eq!(start(&plain), start(&input), "{rate} Hz");
        assert_eq!(delayed.len(), input.len(), "{rate} Hz");
        let difference = largest_difference(&delayed, &plain);
        assert!(difference < 1e-4, "{rate} Hz: {difference}");
        assert_close(peak(&delayed[input.len() - twentieth / 2..]), 0.3, 0.01);
    }
}

/// A filter is where the rate of the chain shows: the low cut takes 3 dB
/// off a tone at the frequency it is set to, and that is another number of
/// samples to a cycle at every rate.
#[test]
fn the_chain_runs_at_the_rate_of_the_recording() {
    let sandbox = Sandbox::new();
    let low_cut = NOTHING_ON.replace(
        "highpass.enabled = false",
        "highpass = { enabled = true, freq_hz = 440.0 }",
    );
    sandbox.write("low-cut.toml", &low_cut);
    for rate in OTHER_RATES {
        let input: Vec<f32> = (0..rate as usize)
            .map(|n| 0.3 * (TAU * 440.0 * n as f32 / rate as f32).sin())
            .collect();
        write_wav_at(rate, &sandbox.path("in.wav"), &input);
        succeeded(&sandbox.run(&["--config", "low-cut.toml", "process", "in.wav", "out.wav"]));
        let output = read_wav_at(rate, &sandbox.path("out.wav"));
        let gain = gain_db(&input, &output);
        assert!((gain + 3.0).abs() < 0.2, "{rate} Hz: {gain} dB");
    }
}

/// With the noise suppression at work, which converts the rate on its way
/// to the network and back: what it lets through is still in step with the
/// original.
#[test]
fn what_the_noise_suppression_lets_through_at_another_rate_is_in_step() {
    let sandbox = Sandbox::new();
    // Nothing but the noise suppression, without a limit to what it may
    // take out, so that the result is what came back from the network.
    let suppressing = NOTHING_ON.replace(
        "denoise.enabled = false",
        "denoise = { enabled = true, reduction_db = 40.0 }",
    );
    sandbox.write("suppressing.toml", &suppressing);
    sandbox.write("plain.toml", NOTHING_ON);

    for rate in OTHER_RATES {
        // A hiss as loud as speech, which the network takes for an "s"
        // and lets pass. No two moments of it are alike, so it shows
        // every sample of a shift.
        let len = rate as usize;
        let input = hiss(0.2, len);
        let process = |config: &str| {
            write_wav_at(rate, &sandbox.path("in.wav"), &input);
            succeeded(&sandbox.run(&["--config", config, "process", "in.wav", "out.wav"]));
            read_wav_at(rate, &sandbox.path("out.wav"))
        };
        let plain = process("plain.toml");
        let cleaned = process("suppressing.toml");
        assert_eq!(cleaned.len(), input.len(), "{rate} Hz");

        // The second half, where the network has settled: shifted against
        // the unprocessed result by `shift` samples, how alike are they?
        let alike = |shift: isize| -> f64 {
            (len / 2..len - 8)
                .map(|n| f64::from(cleaned[n]) * f64::from(plain[(n as isize + shift) as usize]))
                .sum()
        };
        let best = (-8..=8)
            .max_by(|&a, &b| alike(a).total_cmp(&alike(b)))
            .unwrap();
        assert_eq!(best, 0, "{rate} Hz");
        // No fraction of a sample either: it falls off alike to both sides.
        let lopsided = (alike(1) - alike(-1)) / alike(0);
        assert!(lopsided.abs() < 0.05, "{rate} Hz: {lopsided}");
    }
}

#[test]
fn the_noise_of_a_fan_is_turned_down_at_another_rate_too() {
    let sandbox = Sandbox::new();
    for rate in [16_000, 44_100, 96_000] {
        // The fan of `the_noise_of_a_fan_is_turned_down`, as low at this
        // rate as there.
        let weight = 0.05 * RATE as f32 / rate as f32;
        let mut lows = [0.0; 2];
        let input: Vec<f32> = hiss(0.1 * (rate as f32 / RATE as f32).sqrt(), 2 * rate as usize)
            .into_iter()
            .map(|x| {
                lows[0] += weight * (x - lows[0]);
                lows[1] += weight * (lows[0] - lows[1]);
                lows[1]
            })
            .collect();
        write_wav_at(rate, &sandbox.path("in.wav"), &input);
        succeeded(&sandbox.run(&["process", "in.wav", "out.wav"]));
        let output = read_wav_at(rate, &sandbox.path("out.wav"));
        let everything = gain_db(&input, &output);
        assert!(everything < -8.0, "{rate} Hz: {everything} dB");
    }
}

#[test]
fn a_recording_at_a_rate_the_chain_does_not_work_at_is_refused() {
    let sandbox = Sandbox::new();
    for rate in [4_000, 44_101, 50_000, 384_000] {
        let spec = WavSpec {
            sample_rate: rate,
            ..MONO
        };
        WavWriter::create(sandbox.path("in.wav"), spec)
            .unwrap()
            .finalize()
            .unwrap();
        assert_eq!(
            failed(&sandbox.run(&["process", "in.wav", "out.wav"])),
            format!(
                "in.wav: the recording is at {rate} Hz, but the chain works at 8000, 11025, \
                 12000, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000, 176400 or \
                 192000 Hz\n"
            )
        );
        assert!(!sandbox.path("out.wav").exists());
    }
}

#[test]
fn a_recording_that_cannot_be_read_is_named() {
    let sandbox = Sandbox::new();
    sandbox.write("text.wav", "This is not a recording at all.");
    // A download that stopped half way: less in it than it says.
    let cut = sandbox.path("cut.wav");
    write_wav(&cut, &tone(0.1, 4_800));
    std::fs::OpenOptions::new()
        .write(true)
        .open(&cut)
        .unwrap()
        .set_len(10_000)
        .unwrap();

    for name in ["missing.wav", "text.wav", "cut.wav"] {
        let text = failed(&sandbox.run(&["process", name, "out.wav"]));
        assert!(text.starts_with(&format!("{name}: ")), "{text}");
        assert!(!sandbox.path("out.wav").exists(), "{name}");
    }
}

#[test]
fn a_result_that_cannot_be_written_is_named() {
    let sandbox = Sandbox::new();
    write_wav(&sandbox.path("in.wav"), &tone(0.1, 480));
    // A directory that does not exist, and a directory instead of a file.
    for name in ["nowhere/out.wav", "home"] {
        let text = failed(&sandbox.run(&["process", "in.wav", name]));
        assert!(text.starts_with(&format!("{name}: ")), "{text}");
    }
    assert!(!sandbox.path("nowhere").exists());
}

/// `/dev/full` takes no data, like a disk without space left.
#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_is_reported() {
    let sandbox = Sandbox::new();
    // The short one only fails when the file is completed.
    for len in [48, RATE as usize] {
        write_wav(&sandbox.path("in.wav"), &tone(0.1, len));
        let text = failed(&sandbox.run(&["process", "in.wav", "/dev/full"]));
        assert!(text.starts_with("/dev/full: "), "{text}");
    }
}

/// File names on Linux are bytes, not text.
#[cfg(target_os = "linux")]
#[test]
fn names_that_are_not_text_work() {
    use std::os::unix::ffi::OsStrExt;

    let sandbox = Sandbox::new();
    let name = |bytes| OsStr::from_bytes(bytes).to_owned();
    let (config, input, output) = (name(b"k\xfcche"), name(b"\xfc.wav"), name(b"\xf6.wav"));
    let signal = tone(0.1, 24_000);
    std::fs::write(sandbox.0.join(&config), only_gain(-20.0)).unwrap();
    write_wav(&sandbox.0.join(&input), &signal);
    succeeded(&sandbox.run(&[
        OsStr::new("--config"),
        &config,
        OsStr::new("process"),
        &input,
        &output,
    ]));
    let result = read_wav(&sandbox.0.join(&output));
    assert_close(gain_db(&signal, &result), -20.0, 0.05);

    // Where only text makes sense the usual messages apply.
    for (arguments, message) in [
        ([name(b"\xfc"), "x".into()], "unknown command \u{fffd}\n"),
        ([name(b"-\xfc"), "x".into()], "unknown option -\u{fffd}\n"),
        (
            ["--seconds".into(), name(b"\xfc")],
            "--seconds needs a whole number\n",
        ),
    ] {
        let text = failed(&sandbox.run(&arguments));
        assert!(text.starts_with(message), "{text}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_configuration_is_found_where_it_belongs() {
    let sandbox = Sandbox::new();
    let signal = tone(0.1, 24_000);
    write_wav(&sandbox.path("in.wav"), &signal);
    sandbox.write("home/.config/deinklang/config.toml", &only_gain(-10.0));
    sandbox.write(CONFIG, &only_gain(-20.0));
    sandbox.write("named.toml", &only_gain(-30.0));

    let gain = |prepare: &dyn Fn(&mut Command)| {
        let mut program = sandbox.program();
        prepare(&mut program);
        succeeded(
            &program
                .args(["process", "in.wav", "out.wav"])
                .output()
                .unwrap(),
        );
        gain_db(&signal, &read_wav(&sandbox.path("out.wav")))
    };
    // Where the desktop says, else in the home directory. A relative path
    // is not a place.
    assert_close(gain(&|_| {}), -20.0, 0.05);
    let without = |program: &mut Command| {
        program.env_remove("XDG_CONFIG_HOME");
    };
    assert_close(gain(&without), -10.0, 0.05);
    let relative = |program: &mut Command| {
        program.env("XDG_CONFIG_HOME", "config");
    };
    assert_close(gain(&relative), -10.0, 0.05);
    // The command line has the last word.
    let named = |program: &mut Command| {
        program.args(["--config", "named.toml"]);
    };
    assert_close(gain(&named), -30.0, 0.05);
}

#[test]
fn the_microphone_option_takes_the_next_argument_with_it() {
    let sandbox = Sandbox::new();
    if cfg!(windows) {
        // It is refused there, and this is still no request for the help.
        let output = sandbox.run(&["--input", "--help"]);
        assert_eq!(failed(&output), NO_INPUT);
        return;
    }
    sandbox.write(CONFIG, &only_gain(-20.0));
    let signal = tone(0.1, 24_000);
    // Neither is the ID mistaken for the command, nor does it matter to a
    // command without a microphone.
    let output = sandbox.process(&["--input", "devices"], &signal);
    assert_close(gain_db(&signal, &output), -20.0, 0.05);
}

#[test]
fn without_a_configuration_the_defaults_apply_and_nothing_is_written() {
    let sandbox = Sandbox::new();
    let signal = hiss(0.1, 24_000);
    let output = sandbox.process(&[], &signal);
    sandbox.write("empty.toml", "");
    assert_eq!(
        sandbox.process(&["--config", "empty.toml"], &signal),
        output
    );
    assert_eq!(
        sandbox.process(&["--config", "missing.toml"], &signal),
        output
    );

    assert!(!sandbox.path("missing.toml").exists());
    for directory in ["home", "config", "runtime"] {
        let entries = std::fs::read_dir(sandbox.path(directory)).unwrap();
        assert_eq!(entries.count(), 0, "{directory}");
    }
}

#[test]
fn a_broken_configuration_is_named_and_left_alone() {
    let sandbox = Sandbox::new();
    write_wav(&sandbox.path("in.wav"), &tone(0.1, 480));
    for (text, reason) in [
        ("macros = 3", "invalid type"),
        ("[macros\nwarmth = 0.4", "TOML parse error"),
        (
            "[settings]\ninput_gain_db = nan",
            "settings.input_gain_db is not a number that can be used",
        ),
    ] {
        let path = sandbox.write(CONFIG, text);
        let message = failed(&sandbox.run(&["process", "in.wav", "out.wav"]));
        assert!(
            message.starts_with(&format!("{}: ", path.display())),
            "{message}"
        );
        assert!(message.contains(reason), "{message}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
    // Something that is there but is no file is not a missing file.
    let message = failed(&sandbox.run(&["--config", "home", "process", "in.wav", "out.wav"]));
    assert!(message.starts_with("home: "), "{message}");
    assert!(!sandbox.path("out.wav").exists());
}

/// The sandbox has neither a PipeWire socket nor a display.
#[cfg(target_os = "linux")]
#[test]
fn without_a_sound_system_or_a_display_the_program_says_so() {
    let sandbox = Sandbox::new();
    for arguments in [&["devices"][..], &["headless", "--seconds", "0"]] {
        let text = failed(&sandbox.run(arguments));
        assert!(text.starts_with("PipeWire: "), "{arguments:?}: {text}");
    }
    let text = failed(&sandbox.run::<&str>(&[]));
    assert!(text.contains("DISPLAY"), "{text}");
}

/// How the help begins in each language.
const ENGLISH_HELP: &str = "Usage: deinklang [COMMAND]\n";
const GERMAN_HELP: &str = "Aufruf: deinklang [BEFEHL]\n";

#[test]
fn the_help_is_in_the_language_of_the_system() {
    let sandbox = Sandbox::new();
    let help = sandbox.run_in_german(&["--help"]);
    succeeded(&help);
    let text = stdout(&help);
    assert!(text.starts_with(GERMAN_HELP), "{text}");
    // What is typed is the same in every language; what it is given is
    // named in German.
    for word in [
        "devices",
        "headless [--seconds N]",
        "process EIN.wav AUS.wav",
        "service",
        "status",
        "quit",
        "--config DATEI",
        "--for-window",
        "--help",
        "Ohne Befehl öffnet sich das Fenster.",
    ] {
        assert!(text.contains(word), "{word} is missing in {text}");
    }
    // On Windows it is refused.
    assert_eq!(text.contains("--input ID"), !cfg!(windows), "{text}");
    assert_ne!(text, stdout(&sandbox.run(&["--help"])));
    // What takes the place of the system's answer takes it everywhere.
    let help = sandbox
        .program()
        .env(SYSTEM_LANGUAGES, "fr,de-AT,en")
        .arg("-h")
        .output();
    assert_eq!(stdout(&help.unwrap()), text);
}

/// The variables of a Unix system in their order, in the forms they come
/// in.
#[cfg(target_os = "linux")]
#[test]
fn the_variables_of_the_desktop_decide_the_language() {
    let sandbox = Sandbox::new();
    for (variables, expected) in [
        (&[("LANG", "de_DE.UTF-8")][..], GERMAN_HELP),
        (&[("LANG", "de_AT@euro")], GERMAN_HELP),
        (&[("LANG", "de")], GERMAN_HELP),
        (
            &[("LC_ALL", "de_CH.utf8"), ("LANG", "en_US.UTF-8")],
            GERMAN_HELP,
        ),
        (
            &[("LC_MESSAGES", "de_DE"), ("LANG", "en_US.UTF-8")],
            GERMAN_HELP,
        ),
        (
            &[("LANG", "en_US.UTF-8"), ("LANGUAGE", "de:en")],
            GERMAN_HELP,
        ),
        (
            &[("LANG", "fr_FR.UTF-8"), ("LANGUAGE", "fr:de:en")],
            GERMAN_HELP,
        ),
        (&[("LANG", "en_GB.UTF-8")], ENGLISH_HELP),
        (
            &[("LANG", "de_DE.UTF-8"), ("LANGUAGE", "en_GB:de")],
            ENGLISH_HELP,
        ),
        (
            &[("LANG", "de_DE.UTF-8"), ("LC_MESSAGES", "en_US.UTF-8")],
            ENGLISH_HELP,
        ),
        (&[("LANG", "de_DE.UTF-8"), ("LC_ALL", "C")], ENGLISH_HELP),
        (&[("LANG", "POSIX"), ("LANGUAGE", "de")], ENGLISH_HELP),
        (&[("LANG", "C.UTF-8"), ("LANGUAGE", "de")], ENGLISH_HELP),
        // A language the program does not speak, and no system at all.
        (&[("LANG", "fr_FR.UTF-8")], ENGLISH_HELP),
        (&[("LANG", "")], ENGLISH_HELP),
        (&[], ENGLISH_HELP),
    ] {
        let help = sandbox
            .program()
            .envs(variables.iter().copied())
            .arg("-h")
            .output();
        let text = stdout(&help.unwrap());
        assert!(text.starts_with(expected), "{variables:?}: {text}");
    }
}

#[test]
fn the_language_that_was_set_wins_over_the_system() {
    let sandbox = Sandbox::new();
    let english_help = stdout(&sandbox.run(&["--help"]));
    let german_help = stdout(&sandbox.run_in_german(&["--help"]));

    // German on a system that does not say, English on a German one.
    sandbox.write(CONFIG, "language = \"de\"\n");
    assert_eq!(stdout(&sandbox.run(&["--help"])), german_help);
    assert_eq!(
        failed(&sandbox.run(&["dance"])).trim_end(),
        format!("unbekannter Befehl dance\n\n{german_help}").trim_end()
    );
    sandbox.write(CONFIG, "language = \"en\"\n");
    assert_eq!(stdout(&sandbox.run_in_german(&["--help"])), english_help);
    assert_eq!(
        failed(&sandbox.run_in_german(&["--loud"])).trim_end(),
        format!("unknown option --loud\n\n{english_help}").trim_end()
    );
    // Asked to follow the system, it does.
    sandbox.write(CONFIG, "language = \"system\"\n");
    assert_eq!(stdout(&sandbox.run_in_german(&["--help"])), german_help);
    assert_eq!(stdout(&sandbox.run(&["--help"])), english_help);

    // The configuration named on the command line decides for what is
    // done with it.
    sandbox.write("german.toml", "language = \"de\"\n");
    write_wav(&sandbox.path("in.wav"), &tone(0.1, 480));
    let complaint = failed(&sandbox.run(&[
        "--config",
        "german.toml",
        "process",
        "in.wav",
        "nowhere/out.wav",
    ]));
    assert!(complaint.starts_with("nowhere/out.wav: "), "{complaint}");
    let complaint = failed(&sandbox.run(&["--config", "german.toml", "dance"]));
    assert!(
        complaint.starts_with("unbekannter Befehl dance\n\nAufruf: "),
        "{complaint}"
    );
}

#[test]
fn a_language_the_program_does_not_speak_is_not_taken_for_another() {
    let sandbox = Sandbox::new();
    write_wav(&sandbox.path("in.wav"), &tone(0.1, 480));
    let path = sandbox.write(CONFIG, "language = \"fr\"\n");
    let message = failed(&sandbox.run(&["process", "in.wav", "out.wav"]));
    assert!(
        message.starts_with(&format!("{}: ", path.display())),
        "{message}"
    );
    // In the words of the library that read the file, which knows what
    // would have been right.
    for known in ["`system`", "`en`", "`de`"] {
        assert!(message.contains(known), "{message}");
    }
    assert!(!sandbox.path("out.wav").exists());
    // The help does not need the configuration, and falls back on the
    // system.
    assert!(stdout(&sandbox.run_in_german(&["--help"])).starts_with(GERMAN_HELP));
}

#[test]
fn a_configuration_from_before_there_were_languages_still_works() {
    let sandbox = Sandbox::new();
    let signal = tone(0.1, 24_000);
    // Written by a version that knew of no language.
    sandbox.write(CONFIG, &only_gain(-20.0));
    let output = sandbox.process(&[], &signal);
    assert_close(gain_db(&signal, &output), -20.0, 0.05);
    // It leaves the language to the system.
    assert!(stdout(&sandbox.run_in_german(&["--help"])).starts_with(GERMAN_HELP));
    assert!(stdout(&sandbox.run(&["--help"])).starts_with(ENGLISH_HELP));
}

#[test]
fn arguments_that_make_no_sense_are_explained_in_german() {
    let sandbox = Sandbox::new();
    let usage = stdout(&sandbox.run_in_german(&["--help"]));
    for (arguments, message) in [
        (&["--loud"][..], "unbekannte Option --loud"),
        (&["--input"], "--input braucht einen Wert"),
        (&["devices", "--config"], "--config braucht einen Wert"),
        (
            &["headless", "--seconds", "bald"],
            "--seconds braucht eine ganze Zahl",
        ),
        (&["tanzen"], "unbekannter Befehl tanzen"),
        (
            &["process", "in.wav"],
            "process braucht zwei Dateien: EIN.wav und AUS.wav",
        ),
        (&["devices", "alle"], "unerwartetes Argument alle"),
    ] {
        let text = failed(&sandbox.run_in_german(arguments));
        assert_eq!(text.trim_end(), format!("{message}\n\n{usage}").trim_end());
    }
}

#[test]
fn what_goes_wrong_with_a_file_is_said_in_german() {
    let sandbox = Sandbox::new();
    let spec = WavSpec {
        sample_rate: 44_101,
        ..MONO
    };
    WavWriter::create(sandbox.path("in.wav"), spec)
        .unwrap()
        .finalize()
        .unwrap();
    assert_eq!(
        failed(&sandbox.run_in_german(&["process", "in.wav", "out.wav"])),
        "in.wav: die Aufnahme hat 44101 Hz, die Kette arbeitet aber mit 8000, 11025, 12000, \
         16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000, 176400 oder 192000 Hz\n"
    );

    // What the system or a library says about a file stays in their
    // words, behind the name of the file.
    let english = failed(&sandbox.run(&["process", "missing.wav", "out.wav"]));
    let german = failed(&sandbox.run_in_german(&["process", "missing.wav", "out.wav"]));
    assert!(german.starts_with("missing.wav: "), "{german}");
    assert_eq!(german, english);

    let path = sandbox.write(CONFIG, "[settings]\ninput_gain_db = nan");
    assert_eq!(
        failed(&sandbox.run_in_german(&["process", "in.wav", "out.wav"])),
        format!(
            "{}: settings.input_gain_db ist keine Zahl, mit der sich arbeiten lässt\n",
            path.display()
        )
    );
    assert_eq!(
        failed(&sandbox.run(&["process", "in.wav", "out.wav"])),
        format!(
            "{}: settings.input_gain_db is not a number that can be used\n",
            path.display()
        )
    );
}

/// The sandbox has neither a PipeWire socket nor a display.
#[cfg(target_os = "linux")]
#[test]
fn without_a_sound_system_or_a_display_the_program_says_so_in_german() {
    let sandbox = Sandbox::new();
    // In the words of PipeWire, which are not ours to translate.
    for arguments in [&["devices"][..], &["headless", "--seconds", "0"]] {
        let text = failed(&sandbox.run_in_german(arguments));
        assert!(text.starts_with("PipeWire: "), "{arguments:?}: {text}");
    }
    let text = failed(&sandbox.run_in_german::<&str>(&[]));
    let detail = text.strip_prefix("das Fenster ließ sich nicht öffnen: ");
    assert!(
        detail.is_some_and(|detail| detail.contains("DISPLAY")),
        "{text}"
    );
    let text = failed(&sandbox.run::<&str>(&[]));
    assert!(text.starts_with("could not open the window: "), "{text}");
}

#[test]
fn what_makes_no_sense_with_the_service_is_said_before_anything_is_started() {
    let sandbox = Sandbox::new();
    for (arguments, mistake) in [
        (&["status", "now"][..], "unexpected argument now"),
        (&["quit", "it"], "unexpected argument it"),
        (&["service", "please"], "unexpected argument please"),
        // Only a service is somebody's own.
        (&["--for-window"], "unexpected argument --for-window"),
        (
            &["status", "--for-window"],
            "unexpected argument --for-window",
        ),
    ] {
        let text = failed(&sandbox.run(arguments));
        let (first, help) = text.split_once("\n\n").unwrap();
        assert_eq!(first, mistake, "{arguments:?}");
        assert!(help.starts_with(ENGLISH_HELP), "{arguments:?}: {help}");
    }
    // A microphone that nothing could be called is not passed on to
    // anybody. On Windows none is, and that is what is said.
    let said = |elsewhere, on_windows| if cfg!(windows) { on_windows } else { elsewhere };
    for command in [&["devices"][..], &["service"], &[]] {
        let arguments = [&["--input", "usb\nmic"], command].concat();
        assert_eq!(
            failed(&sandbox.run(&arguments)),
            said("--input: input contains a control character\n", NO_INPUT)
        );
        let arguments = [&["--input", "usb\tmic"], command].concat();
        assert_eq!(
            failed(&sandbox.run_in_german(&arguments)),
            said(
                "--input: input enthält ein Steuerzeichen\n",
                NO_INPUT_IN_GERMAN
            )
        );
    }
    let long = "x".repeat(2000);
    assert_eq!(
        failed(&sandbox.run(&["--input", &long, "status"])),
        said("--input: input is too long\n", NO_INPUT)
    );
    let entries = std::fs::read_dir(sandbox.path("runtime")).unwrap();
    assert_eq!(entries.count(), 0);
}

/// What the program does on Windows as long as it has no service there: it
/// says so to whoever reads its output, although Windows opens no console
/// for it, and keeps a log where nobody would read what it says.
#[cfg(windows)]
#[test]
fn on_windows_a_program_for_the_desktop_answers_all_the_same() {
    let sandbox = Sandbox::new();
    for (output, message) in [
        (
            sandbox.run(&["status"]),
            "the service is not supported on this platform yet\n",
        ),
        (
            sandbox.run_in_german(&["status"]),
            "auf diesem System wird der Dienst noch nicht unterstützt\n",
        ),
        (sandbox.run(&["devices", "--input", "usb"]), NO_INPUT),
    ] {
        assert_eq!(failed(&output), message);
    }
    assert!(!sandbox.path("state").exists());

    // A window that does not get as far as opening.
    let config = sandbox.write(CONFIG, "macros = 3");
    let complaint = failed(&sandbox.run::<&str>(&[]));
    assert!(complaint.starts_with(&config.display().to_string()));
    let log = std::fs::read_to_string(sandbox.path("state/deinklang/window.log")).unwrap();
    let facts = concat!("Deinklang ", env!("CARGO_PKG_VERSION"), ", build ");
    assert!(
        log.contains(facts) && log.contains(", on Windows 10.0."),
        "{log}"
    );
    assert!(log.contains(complaint.lines().next().unwrap()), "{log}");
}

/// The service as a user meets it, without a sound system: it runs, and
/// says that it has no sound.
#[cfg(target_os = "linux")]
mod service {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::process::{Child, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use deinklang_service::client::{Order, Patience, Remote, establish, nobody};
    use deinklang_service::config::Config;
    use deinklang_service::host::linux::Linux;
    use deinklang_service::host::{Host, NativeLauncher};
    use deinklang_service::link::{Line, Link};
    use deinklang_service::proto::{Event, Lifetime, Request, Role};
    use deinklang_service::wire::{
        self, Closing, FromClient, FromService, Hello, PROGRAM, PROTOCOL, Refusal, Refused,
        Violation,
    };

    use super::*;

    /// How long anything may take before a test gives up. Nothing waits
    /// this long unless something is broken.
    const PATIENCE: Duration = Duration::from_secs(60);

    #[track_caller]
    fn eventually<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
        let give_up = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < give_up, "gave up waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn signal(name: &str, process: u32) {
        let sent = Command::new("sh")
            .args(["-c", "kill -s \"$1\" \"$2\"", "sh", name])
            .arg(process.to_string())
            .status();
        assert!(sent.unwrap().success(), "{name} to {process}");
    }

    /// A place for a service: a sandbox, with a runtime directory that is
    /// the user's alone, like a real one, and whose name is short enough
    /// for a socket in it.
    struct Place {
        sandbox: Sandbox,
        runtime: PathBuf,
    }

    impl Place {
        fn new() -> Self {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            let count = COUNT.fetch_add(1, Ordering::Relaxed);
            let name = format!("deinklang-cl-{}-{count}", std::process::id());
            let runtime = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&runtime);
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&runtime)
                .unwrap();
            Self {
                sandbox: Sandbox::new(),
                runtime,
            }
        }

        fn program(&self) -> Command {
            let mut program = self.sandbox.program();
            program.env("XDG_RUNTIME_DIR", &self.runtime);
            program
        }

        fn run(&self, arguments: &[&str]) -> Output {
            self.program().args(arguments).output().unwrap()
        }

        fn run_in_german(&self, arguments: &[&str]) -> Output {
            let mut program = self.program();
            program.env(GERMAN.0, GERMAN.1);
            program.args(arguments).output().unwrap()
        }

        /// What the service keeps in the runtime directory.
        fn file(&self, name: &str) -> PathBuf {
            self.runtime.join("deinklang").join(name)
        }

        /// The way a client finds the service.
        fn host(&self) -> Linux {
            Linux::at(self.runtime.join("deinklang"))
        }

        /// The line of a window to the service, once it is up.
        fn window(&self) -> Remote {
            let dialer = self.host().dialer().unwrap();
            let mut link = Remote::new(dialer, None, hello(), None, Patience::default(), nobody());
            let first = eventually("the line of a window", || link.next_event());
            assert!(matches!(first, Event::Welcome(_)), "{first:?}");
            link
        }

        /// A connection to the service that says what it likes.
        fn raw(&self) -> UnixStream {
            let stream = UnixStream::connect(self.file("service.sock")).unwrap();
            stream.set_read_timeout(Some(PATIENCE)).unwrap();
            stream
        }

        /// Starts the service and waits until it says that it listens.
        fn start(&self, arguments: &[&str]) -> Running {
            let mut child = self
                .program()
                .arg("service")
                .args(arguments)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let said = BufReader::new(child.stderr.take().unwrap());
            let (hear, log) = channel();
            std::thread::spawn(move || {
                for line in said.lines().map_while(Result::ok) {
                    if hear.send(line).is_err() {
                        break;
                    }
                }
            });
            let mut running = Running { child, log };
            let process = running.child.id();
            assert_eq!(
                running.line(),
                format!("The service is running (process {process}).")
            );
            running
        }

        fn status(&self) -> Vec<String> {
            let output = self.run(&["status"]);
            succeeded(&output);
            stdout(&output).lines().map(str::to_owned).collect()
        }

        #[track_caller]
        fn assert_no_service(&self) {
            let output = self.run(&["status"]);
            assert_eq!(stderr(&output), "");
            assert_eq!(stdout(&output), "No service is running.\n");
            // For scripts that ask: neither success nor a failure.
            assert_eq!(output.status.code(), Some(3));
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.runtime);
        }
    }

    fn hello() -> Hello {
        Hello {
            protocol: PROTOCOL,
            program: PROGRAM.into(),
            role: Role::Window,
        }
    }

    /// A service that was started here. It does not outlive the test.
    struct Running {
        child: Child,
        log: Receiver<String>,
    }

    impl Running {
        /// The next line it says for itself.
        #[track_caller]
        fn line(&mut self) -> String {
            self.log
                .recv_timeout(PATIENCE)
                .expect("the service said nothing")
        }

        /// Waits for it to end by itself: what it ended with, what it
        /// printed, and what else it had to say.
        #[track_caller]
        fn ended(mut self) -> (Option<i32>, String, Vec<String>) {
            let status = eventually("the service to end", || self.child.try_wait().unwrap());
            let mut printed = String::new();
            let mut out = self.child.stdout.take().unwrap();
            out.read_to_string(&mut printed).unwrap();
            let rest = self.log.iter().collect();
            (status.code(), printed, rest)
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    #[test]
    fn the_service_runs_without_a_window_until_it_is_asked_to_end() {
        let place = Place::new();
        // Nothing runs, and there is nothing to end.
        place.assert_no_service();
        let nothing = place.run_in_german(&["status"]);
        assert_eq!(stdout(&nothing), "Es läuft kein Dienst.\n");
        assert_eq!(nothing.status.code(), Some(3));
        let nothing = place.run(&["quit"]);
        succeeded(&nothing);
        assert_eq!(stdout(&nothing), "No service is running.\n");
        // Asking has left nothing behind.
        assert_eq!(std::fs::read_dir(&place.runtime).unwrap().count(), 0);

        let service = place.start(&[]);
        let process = service.child.id();
        // Nobody else gets at it: the directory is the user's alone, and
        // so are the socket and the lock. The sticky bit keeps what tidies
        // the runtime directory from taking them for forgotten.
        assert_eq!(mode(&place.runtime.join("deinklang")), 0o700);
        assert_eq!(mode(&place.file("service.sock")), 0o1600);
        assert_eq!(mode(&place.file("service.lock")), 0o1600);
        let found = std::fs::symlink_metadata(place.file("service.sock")).unwrap();
        assert!(std::os::unix::fs::FileTypeExt::is_socket(
            &found.file_type()
        ));

        let said = place.status();
        assert_eq!(
            said[0],
            format!("Service: running (process {process}, version {PROGRAM})")
        );
        assert_eq!(said[1], "Windows: 0");
        // In the words of PipeWire, which is not there.
        assert!(said[2].starts_with("Sound: none (PipeWire: "), "{said:?}");
        assert_eq!(said[3], "Processing: on");
        assert_eq!(said[4], "Ends: when it is told to (`quit`)");
        let file = place.sandbox.path(CONFIG);
        assert_eq!(said[5], format!("Configuration: {}", file.display()));
        assert_eq!(said.len(), 6);
        let german = place.run_in_german(&["status"]);
        succeeded(&german);
        let german = stdout(&german);
        assert!(
            german.starts_with(&format!("Dienst: läuft (Prozess {process}, ")),
            "{german}"
        );
        assert!(german.contains("\nTon: keiner (PipeWire: "), "{german}");

        // There is one service per user.
        assert_eq!(
            failed(&place.run(&["service"])),
            "the service is already running\n"
        );
        assert_eq!(
            failed(&place.run_in_german(&["service"])),
            "der Dienst läuft schon\n"
        );
        // One that a window starts for itself a moment too late has
        // nothing to do and nothing to complain about.
        let late = place.run(&["service", "--for-window"]);
        succeeded(&late);
        assert_eq!(stdout(&late), "");
        assert_eq!(place.status()[0], said[0]);

        let asked = place.run(&["quit"]);
        succeeded(&asked);
        assert_eq!(stdout(&asked), "The service has ended.\n");
        // When `quit` returns it has: nobody listens, and the next one
        // can start.
        assert!(!place.file("service.sock").exists());
        place.assert_no_service();
        let (code, printed, rest) = service.ended();
        assert_eq!(code, Some(0));
        assert_eq!(printed, "");
        assert_eq!(rest, ["The service ends: it was asked to."]);

        let next = place.start(&[]);
        let asked = place.run_in_german(&["quit"]);
        succeeded(&asked);
        assert_eq!(stdout(&asked), "Der Dienst ist beendet.\n");
        assert_eq!(next.ended().0, Some(0));
    }

    #[test]
    fn a_signal_ends_the_service_in_order_with_what_was_set_on_disk() {
        for signals in [&["TERM"][..], &["INT"], &["HUP"], &["TERM", "HUP"]] {
            let place = Place::new();
            let service = place.start(&[]);
            let process = service.child.id();

            // Two windows: what one sets, the other sees.
            let mut one = place.window();
            let mut other = place.window();
            assert_eq!(place.status()[1], "Windows: 2");
            let mut config = Config::default();
            config.macros.warmth = 0.4;
            one.send(Request::SetConfig(Box::new(config.clone())));
            let seen = eventually("the change at the other window", || {
                match other.next_event()? {
                    Event::Config { config, .. } => Some(*config),
                    _ => None,
                }
            });
            assert_eq!(seen, config);
            // Too soon for it to have been written, on any machine that
            // is not kept from its work for the better part of a second.
            let file = place.sandbox.path(CONFIG);

            // What a session that ends sends comes in quick succession,
            // and is one request to end.
            for name in signals {
                signal(name, process);
            }
            let (code, printed, rest) = service.ended();
            assert_eq!(code, Some(0), "{signals:?}: {rest:?}");
            assert_eq!(printed, "");
            assert_eq!(
                rest,
                ["The service ends: it received a signal."],
                "{signals:?}"
            );
            assert_eq!(Config::load(&file).unwrap(), config, "{signals:?}");
            assert!(!place.file("service.sock").exists());
            // The windows are told, and do not start another unasked.
            for window in [&one, &other] {
                let down = eventually("the window to notice", || match window.line() {
                    Line::Down(outage) => Some(outage),
                    _ => None,
                });
                assert_eq!(down, deinklang_service::link::Outage::Ended);
            }
            place.assert_no_service();
        }
    }

    #[test]
    fn a_service_whose_socket_file_is_gone_still_ends_when_it_is_told_or_asked_to() {
        // Told by the system.
        for signals in [&["TERM"][..], &["INT"], &["TERM", "HUP"]] {
            let place = Place::new();
            let service = place.start(&[]);
            std::fs::remove_file(place.file("service.sock")).unwrap();
            for name in signals {
                signal(name, service.child.id());
            }
            let (code, _, rest) = service.ended();
            assert_eq!(code, Some(0), "{signals:?}: {rest:?}");
            assert_eq!(rest, ["The service ends: it received a signal."]);
        }

        // Asked by a window that has been there since before: nobody
        // else finds the service any more.
        let place = Place::new();
        let service = place.start(&[]);
        let mut window = place.window();
        std::fs::remove_file(place.file("service.sock")).unwrap();
        place.assert_no_service();
        window.send(Request::Quit);
        let (code, _, rest) = service.ended();
        assert_eq!(code, Some(0), "{rest:?}");
        assert_eq!(rest, ["The service ends: it was asked to."]);
        // It let go of the lock: the next one starts.
        let next = place.start(&[]);
        succeeded(&place.run(&["quit"]));
        assert_eq!(next.ended().0, Some(0));
    }

    #[test]
    fn a_service_whose_directory_was_removed_ends_without_touching_the_one_in_its_place() {
        // The runtime directory goes with the session. A service that
        // outlives it has nothing there any more, and the next session's
        // service takes the place.
        let place = Place::new();
        let first = place.start(&[]);
        std::fs::remove_dir_all(place.runtime.join("deinklang")).unwrap();
        place.assert_no_service();
        let second = place.start(&[]);
        let process = second.child.id();
        let running = format!("Service: running (process {process}, version {PROGRAM})");
        assert_eq!(place.status()[0], running);

        // The first is told to end. It does, and what wakes it for that
        // does not go through the place, where the second listens now.
        signal("TERM", first.child.id());
        let (code, _, rest) = first.ended();
        assert_eq!(code, Some(0), "{rest:?}");
        assert_eq!(rest, ["The service ends: it received a signal."]);
        // The second has not heard of any of it: its socket is where it
        // was, nobody has connected to it but those who asked how it is
        // doing, and it goes on.
        assert!(place.file("service.sock").exists());
        assert_eq!(place.status()[0], running);
        assert_eq!(place.status()[1], "Windows: 0");
        succeeded(&place.run(&["quit"]));
        let (code, _, rest) = second.ended();
        assert_eq!(code, Some(0));
        assert_eq!(rest, ["The service ends: it was asked to."]);
    }

    #[test]
    fn a_service_that_was_killed_is_followed_by_the_next_at_once() {
        let place = Place::new();
        let mut service = place.start(&[]);
        let window = place.window();
        signal("KILL", service.child.id());
        service.child.wait().unwrap();
        // What it left behind: a socket nobody listens on, and its lock.
        assert!(place.file("service.sock").exists());
        assert!(place.file("service.lock").exists());
        place.assert_no_service();
        let down = eventually("the window to notice", || match window.line() {
            Line::Down(outage) => Some(outage),
            _ => None,
        });
        // The window had nothing to start another with.
        assert_eq!(down, deinklang_service::link::Outage::NoService);
        let nothing = place.run(&["quit"]);
        succeeded(&nothing);
        assert_eq!(stdout(&nothing), "No service is running.\n");

        let next = place.start(&[]);
        assert_eq!(place.status()[1], "Windows: 0");
        succeeded(&place.run(&["quit"]));
        assert_eq!(next.ended().0, Some(0));
    }

    #[test]
    fn without_a_private_place_there_is_no_service() {
        let sandbox = Sandbox::new();
        for command in ["service", "status", "quit"] {
            let missing = sandbox
                .program()
                .env_remove("XDG_RUNTIME_DIR")
                .arg(command)
                .output()
                .unwrap();
            assert_eq!(
                failed(&missing),
                "XDG_RUNTIME_DIR is not set, so there is no place for the service\n"
            );
            let relative = sandbox
                .program()
                .env("XDG_RUNTIME_DIR", "runtime")
                .env(GERMAN.0, GERMAN.1)
                .arg(command)
                .output()
                .unwrap();
            assert_eq!(
                failed(&relative),
                "XDG_RUNTIME_DIR ist nicht gesetzt, also gibt es keinen Ort für den Dienst\n"
            );
        }

        // A runtime directory that others can write to is none.
        let place = Place::new();
        let open = std::fs::Permissions::from_mode(0o770);
        std::fs::set_permissions(&place.runtime, open).unwrap();
        for command in ["service", "status", "quit"] {
            assert_eq!(
                failed(&place.run(&[command])),
                format!(
                    "{} is not yours alone, so the service could not be kept to yourself \
                     there\n",
                    place.runtime.display()
                )
            );
        }
        assert_eq!(std::fs::read_dir(&place.runtime).unwrap().count(), 0);
    }

    #[test]
    fn a_client_that_does_not_keep_to_the_protocol_is_let_go_of_and_nobody_else() {
        let place = Place::new();
        let service = place.start(&[]);
        let mut steady = place.window();

        let last_words = |mut client: UnixStream| {
            let mut said = Vec::new();
            // Until the service hangs up.
            let _ = client.read_to_end(&mut said);
            let line = said
                .split(|byte| *byte == b'\n')
                .rfind(|line| !line.is_empty());
            line.map(|line| wire::decode_service(line).unwrap())
        };
        let closing = |violation| Some(FromService::Closing(Closing::Violation(violation)));

        // Something that is not the protocol at all.
        let mut browser = place.raw();
        browser.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        assert_eq!(last_words(browser), closing(Violation::Malformed));
        // A line that is longer than any line may be.
        let mut endless = place.raw();
        // Whether all of it is taken does not matter.
        let _ = endless.write_all(&vec![b'x'; 70_000]);
        assert_eq!(last_words(endless), closing(Violation::TooLong));
        // A client that was welcomed and then sends numbers nobody can
        // work with.
        let mut odd = place.raw();
        odd.write_all(&wire::encode_client(&FromClient::Hello(hello())))
            .unwrap();
        odd.write_all(b"{\"type\":\"set_config\",\"config\":{\"macros\":{\"air\":1e60}}}\n")
            .unwrap();
        assert_eq!(last_words(odd), closing(Violation::Unusable));

        // One that says hello, and once it is welcomed neither reads
        // nor goes. Its welcome it reads: by then it is a client, and
        // counted as a window by whoever asks from here on.
        let mut deaf = place.raw();
        deaf.write_all(&wire::encode_client(&FromClient::Hello(hello())))
            .unwrap();
        let mut welcome = String::new();
        BufReader::new(&deaf).read_line(&mut welcome).unwrap();
        let welcome = wire::decode_service(welcome.trim_end().as_bytes());
        assert!(matches!(welcome, Ok(FromService::Event(Event::Welcome(_)))));
        let watch = FromClient::Request(Request::Watch(true));
        deaf.write_all(&wire::encode_client(&watch)).unwrap();

        // The service goes on for everybody else. It answers while the
        // one that does not read still counts as a window: it has not
        // waited for that one until it gave up on it.
        for _ in 0..5 {
            let said = place.status();
            assert_eq!(said[1], "Windows: 2", "{said:?}");
        }
        steady.send(Request::SetBypass(true));
        eventually("the service to do as it is asked", || {
            (place.status()[3] != "Processing: on").then_some(())
        });
        assert_eq!(steady.line(), Line::Up);
        drop(deaf);
        succeeded(&place.run(&["quit"]));
        assert_eq!(service.ended().0, Some(0));
    }

    #[test]
    fn a_service_whose_places_are_taken_says_so_and_is_ended_once_it_can_listen() {
        let place = Place::new();
        let service = place.start(&[]);
        // As many clients as it takes: commands that look in, and stay.
        let tool = FromClient::Hello(Hello {
            role: Role::Tool,
            ..hello()
        });
        let looking_in = || {
            let mut client = place.raw();
            client.write_all(&wire::encode_client(&tool)).unwrap();
            let mut welcome = String::new();
            BufReader::new(&client).read_line(&mut welcome).unwrap();
            let welcome = wire::decode_service(welcome.trim_end().as_bytes());
            assert!(matches!(welcome, Ok(FromService::Event(Event::Welcome(_)))));
            client
        };
        let clients: Vec<UnixStream> = (0..16).map(|_| looking_in()).collect();
        // And as many more as it listens to: connections that say
        // nothing. The next one is told that there is no room and let
        // go of, whatever it would have said: the end of a line without
        // a word is what a service leaves that has gone, and this one
        // has not. It gives up on those that say nothing after a while,
        // so they are made anew until all were there for the next one.
        let file = place.sandbox.path("config/deinklang/config.toml");
        let silent = eventually("every place to be taken", || {
            let silent: Vec<UnixStream> = (0..8).map(|_| place.raw()).collect();
            let mut said = String::new();
            let _ = place.raw().read_to_string(&mut said);
            let said = wire::decode_service(said.trim_end().as_bytes());
            let no_room = Ok(FromService::Refused(Refused {
                reason: Refusal::Full,
                protocol: PROTOCOL,
                program: PROGRAM.into(),
                process: service.child.id(),
                lifetime: Lifetime::Stays,
                config_file: Some(file.display().to_string()),
            }));
            (said == no_room).then_some(silent)
        });

        // Whoever asks next is told that, and not that nothing runs.
        assert_eq!(
            failed(&place.run(&["status"])),
            "the service takes no more connections\n"
        );
        assert_eq!(
            failed(&place.run_in_german(&["status"])),
            "der Dienst nimmt keine weitere Verbindung an\n"
        );
        // Once it has room to listen, it can be told to end. It has
        // when it says what is wrong with something that is not the
        // protocol: one that it turns away it does not listen to.
        drop(silent);
        eventually("room to be listened to", || {
            let mut probe = place.raw();
            // Whether it still takes it does not matter.
            let _ = probe.write_all(b"not the protocol\n");
            let mut said = String::new();
            let _ = probe.read_to_string(&mut said);
            said.contains("\"violation\"").then_some(())
        });
        let asked = place.run(&["quit"]);
        succeeded(&asked);
        assert_eq!(stdout(&asked), "The service has ended.\n");
        let (code, printed, rest) = service.ended();
        assert_eq!((code, printed.as_str()), (Some(0), ""));
        assert_eq!(rest, ["The service ends: it was asked to."]);
        place.assert_no_service();
        drop(clients);
    }

    #[test]
    fn quit_does_not_take_a_service_that_turns_it_away_for_one_that_has_ended() {
        // A service whose places are all taken, also those of whoever
        // has not said hello yet, tells everybody who comes that there
        // is no room and hangs up. No client can hold such a place for
        // longer than `quit` goes on trying, so something stands in for
        // that service here which does the same for as long as it is
        // asked: with those words, and, as something else in its place
        // might, without any.
        for with_a_word in [true, false] {
            let place = Place::new();
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(place.runtime.join("deinklang"))
                .unwrap();
            let listener = UnixListener::bind(place.file("service.sock")).unwrap();
            let full = wire::encode_service(&FromService::Refused(Refused {
                reason: Refusal::Full,
                protocol: PROTOCOL,
                program: PROGRAM.into(),
                process: std::process::id(),
                lifetime: Lifetime::Stays,
                config_file: None,
            }));
            let turned_away = Arc::new(AtomicUsize::new(0));
            let over = Arc::new(AtomicBool::new(false));
            let standing_in = {
                let (turned_away, over) = (turned_away.clone(), over.clone());
                std::thread::spawn(move || {
                    for stream in listener.incoming() {
                        if over.load(Ordering::SeqCst) {
                            break;
                        }
                        // Whether it still takes it does not matter. It
                        // is closed with whatever it said unread.
                        if let (Ok(mut stream), true) = (stream, with_a_word) {
                            let _ = stream.write_all(&full);
                        }
                        turned_away.fetch_add(1, Ordering::SeqCst);
                    }
                })
            };

            // It tries for as long as a service is given to end, and
            // then says what is the case: the service is there.
            let asked = if with_a_word {
                failed(&place.run(&["quit"]))
            } else {
                failed(&place.run_in_german(&["quit"]))
            };
            let said = if with_a_word {
                "the service takes no more connections\n"
            } else {
                "der Dienst nimmt keine weitere Verbindung an\n"
            };
            assert_eq!(asked, said);
            assert!(turned_away.load(Ordering::SeqCst) > 1);
            if with_a_word {
                // A command that looks in is told the same, at once.
                assert_eq!(failed(&place.run(&["status"])), said);
            }

            over.store(true, Ordering::SeqCst);
            drop(UnixStream::connect(place.file("service.sock")).unwrap());
            standing_in.join().unwrap();
        }
    }

    #[test]
    fn a_window_starts_a_service_for_itself_that_ends_a_moment_after_it() {
        let place = Place::new();
        // The program as a window starts it, saying nothing to anybody.
        let program = place.program();
        let environment: Vec<_> = program
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
            .collect();
        let directory = place.sandbox.0.clone();
        let launcher = NativeLauncher::new(move |order| {
            let mut service = Command::new(env!("CARGO_BIN_EXE_deinklang"));
            service.env_clear().envs(environment.iter().cloned());
            service.current_dir(&directory).stderr(Stdio::null());
            service.arg("service");
            if order.lifetime == Lifetime::WithWindows {
                service.arg("--for-window");
            }
            service
        });
        let dialer = place.host().dialer().unwrap();
        let (lifetime, patience) = (Lifetime::WithWindows, Patience::default());
        let outcome = establish(
            &dialer,
            Some(&launcher),
            &hello(),
            &Order::lasting(lifetime),
            &patience,
            &nobody(),
        );
        let (window, welcome) = outcome.unwrap();
        let process = welcome.service.process;
        // Whatever happens next, it does not outlive the test.
        struct Stopped(u32);
        impl Drop for Stopped {
            fn drop(&mut self) {
                let _ = Command::new("sh")
                    .args(["-c", "kill -s KILL \"$1\" 2>/dev/null", "sh"])
                    .arg(self.0.to_string())
                    .status();
            }
        }
        let _stopped = Stopped(process);
        assert_ne!(process, std::process::id());
        assert_eq!(welcome.service.lifetime, Lifetime::WithWindows);
        assert!(welcome.service.untouched);
        let said = place.status();
        assert_eq!(said[1], "Windows: 1");
        assert_eq!(said[4], "Ends: with its last window");
        // Somebody who wants one that stays is told whose this is.
        let refused = failed(&place.run(&["service"]));
        assert!(
            refused.starts_with("the service is already running; a window started it"),
            "{refused}"
        );

        // The window goes, and comes back in time: the service is still
        // the same.
        drop(window);
        let order = Order::lasting(lifetime);
        let outcome = establish(&dialer, None, &hello(), &order, &patience, &nobody());
        let (window, welcome) = outcome.unwrap();
        assert_eq!(welcome.service.process, process);
        // It goes for good, and so does the service.
        let gone = Instant::now();
        drop(window);
        eventually("the service to end", || {
            (place.run(&["status"]).status.code() == Some(3)).then_some(())
        });
        assert!(
            gone.elapsed() >= Duration::from_secs(2),
            "{:?}",
            gone.elapsed()
        );
        assert!(!place.file("service.sock").exists());
    }
}
