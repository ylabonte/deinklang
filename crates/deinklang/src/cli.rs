//! The commands that work without a window.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use deinklang_dsp::VoiceChain;
use deinklang_dsp::chain::sample_rate_list;
use deinklang_engine::SAMPLE_RATE;
use deinklang_engine::identity::VIRTUAL_MIC_NAME;
use deinklang_service::audio::System;
use deinklang_service::config::Config;
use deinklang_service::core::Core;
use deinklang_service::proto::{AudioState, Event, Live, Request, Status};

/// Prints a line. `false` means nobody is reading any more (the output was
/// piped into something that has exited), which is a reason to stop quietly
/// rather than an error.
fn say(line: std::fmt::Arguments<'_>) -> bool {
    writeln!(std::io::stdout(), "{line}").is_ok()
}

pub fn devices() -> Result<(), String> {
    let inputs = deinklang_engine::inputs().map_err(|e| e.to_string())?;
    if inputs.is_empty() {
        say(format_args!("No microphones found."));
    }
    for input in inputs {
        if !say(format_args!("{}\n    {}", input.name, input.id)) {
            break;
        }
    }
    Ok(())
}

/// Runs the chain without a window and prints the meters once per second.
pub fn headless(config: &Config, seconds: Option<u64>) -> Result<(), String> {
    // Without a place to write to: this command only reads the configuration.
    let mut core = Core::new(System::default(), config.clone(), None);
    core.attach();
    core.handle(Request::Watch(true));

    let rate = SAMPLE_RATE as f32;
    let delay_ms = config.effective_settings().latency_samples(rate) as f32 * 1000.0 / rate;
    let started = Instant::now();
    let mut announced = false;
    let mut ticked = false;
    loop {
        while let Some(event) = core.next_event() {
            let heard = match event {
                Event::Status(Status {
                    audio: AudioState::Failed(message),
                    ..
                }) => return Err(message),
                Event::Live(Live {
                    meters: Some(m), ..
                }) => say(format_args!(
                    "in {:6.1} dBFS | out {:6.1} dBFS | gate {:4.1} | comp {:4.1} | de-ess {:4.1} | limit {:4.1} | voice {:3.0} %",
                    m.input_peak_db,
                    m.output_peak_db,
                    m.gate_db,
                    m.compressor_db,
                    m.deesser_db,
                    m.limiter_db,
                    m.voice * 100.0
                )),
                Event::Live(Live { meters: None, .. }) => {
                    say(format_args!("waiting for audio ..."))
                }
                _ => true,
            };
            if !heard {
                return Ok(());
            }
        }
        if !announced {
            announced = true;
            if !say(format_args!(
                "Running. Select \"{VIRTUAL_MIC_NAME}\" as microphone in your voice chat. \
                 Processing delay: {delay_ms:.1} ms. Ctrl+C stops."
            )) {
                return Ok(());
            }
        }
        if ticked && seconds.is_some_and(|s| started.elapsed() >= Duration::from_secs(s)) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(1));
        core.tick(started.elapsed().as_secs_f64());
        ticked = true;
    }
}

/// Runs a recording through the chain, for comparing settings on the same
/// material. The chain runs at the rate of the recording, and the result
/// has that rate too.
pub fn process(config: &Config, input: &Path, output: &Path) -> Result<(), String> {
    let mut reader =
        hound::WavReader::open(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let spec = reader.spec();
    let rate = spec.sample_rate as f32;
    if !deinklang_dsp::supports(rate) {
        return Err(format!(
            "{}: the recording has {} Hz, but the chain works at {} Hz",
            input.display(),
            spec.sample_rate,
            sample_rate_list()
        ));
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
    .map_err(|e| format!("{}: {e}", input.display()))?;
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
    .map_err(|e| format!("{}: {e}", output.display()))?;
    for &sample in &processed[latency..] {
        writer
            .write_sample(sample)
            .map_err(|e| format!("{}: {e}", output.display()))?;
    }
    writer
        .finalize()
        .map_err(|e| format!("{}: {e}", output.display()))
}
