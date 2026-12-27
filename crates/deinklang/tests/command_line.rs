//! The built program as a user meets it on the command line: arguments,
//! exit codes, messages and files.
//!
//! Nothing here may reach a sound system or open a window. Every program is
//! started with an empty environment in which all places it looks at are
//! private and empty (see [`Sandbox::program`]). That environment names no
//! language either, whatever the machine the tests run on speaks: the
//! program speaks English unless a test says otherwise.

use std::f32::consts::TAU;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

const RATE: u32 = 48_000;

/// What a German desktop sets `LANG` to.
const GERMAN: &str = "de_DE.UTF-8";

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
        self.0.join(name)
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
        program
    }

    fn run<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Output {
        self.program().args(arguments).output().unwrap()
    }

    /// Runs the program on a system that is set to German.
    fn run_in_german<S: AsRef<OsStr>>(&self, arguments: &[S]) -> Output {
        self.program()
            .env("LANG", GERMAN)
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
    sandbox.write("config/deinklang/config.toml", "macros = 3");
    let help = sandbox.run(&["--help"]);
    succeeded(&help);
    let text = stdout(&help);
    assert!(text.starts_with("Usage: deinklang [COMMAND]\n"), "{text}");
    for word in [
        "devices",
        "headless [--seconds N]",
        "process IN.wav OUT.wav",
        "--input ID",
        "--config FILE",
        "--help",
    ] {
        assert!(text.contains(word), "{word} is missing in {text}");
    }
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
    sandbox.write("config/deinklang/config.toml", NOTHING_ON);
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
    sandbox.write("config/deinklang/config.toml", NOTHING_ON);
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
    assert_eq!(sandbox.process(&[], &[]), []);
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
    sandbox.write("config/deinklang/config.toml", &only_gain(-20.0));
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
    sandbox.write("config/deinklang/config.toml", &only_gain(-20.0));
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
        let path = sandbox.write("config/deinklang/config.toml", text);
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
        "--input ID",
        "--config DATEI",
        "--help",
        "Ohne Befehl öffnet sich das Fenster.",
    ] {
        assert!(text.contains(word), "{word} is missing in {text}");
    }
    assert_ne!(text, stdout(&sandbox.run(&["--help"])));

    // The variables of a Unix system in their order, in the forms they
    // come in.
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
    sandbox.write("config/deinklang/config.toml", "language = \"de\"\n");
    assert_eq!(stdout(&sandbox.run(&["--help"])), german_help);
    assert_eq!(
        failed(&sandbox.run(&["dance"])).trim_end(),
        format!("unbekannter Befehl dance\n\n{german_help}").trim_end()
    );
    sandbox.write("config/deinklang/config.toml", "language = \"en\"\n");
    assert_eq!(stdout(&sandbox.run_in_german(&["--help"])), english_help);
    assert_eq!(
        failed(&sandbox.run_in_german(&["--loud"])).trim_end(),
        format!("unknown option --loud\n\n{english_help}").trim_end()
    );
    // Asked to follow the system, it does.
    sandbox.write("config/deinklang/config.toml", "language = \"system\"\n");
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
    let path = sandbox.write("config/deinklang/config.toml", "language = \"fr\"\n");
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
    sandbox.write("config/deinklang/config.toml", &only_gain(-20.0));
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

    let path = sandbox.write(
        "config/deinklang/config.toml",
        "[settings]\ninput_gain_db = nan",
    );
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
