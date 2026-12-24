//! The commands that work without a window.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use stimmwerk_dsp::VoiceChain;
use stimmwerk_engine::{Engine, EngineConfig, SAMPLE_RATE, StreamState};

use crate::config::Config;

/// Name of the virtual microphone as shown in other programs.
pub const VIRTUAL_MIC_NAME: &str = "Stimmwerk Mikrofon";

/// Prints a line. `false` means nobody is reading any more (the output was
/// piped into something that has exited), which is a reason to stop quietly
/// rather than an error.
fn say(line: std::fmt::Arguments<'_>) -> bool {
    writeln!(std::io::stdout(), "{line}").is_ok()
}

pub fn devices() -> Result<(), String> {
    let inputs = stimmwerk_engine::inputs().map_err(|e| e.to_string())?;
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
    let mut engine = Engine::start(EngineConfig {
        input: config.input.clone(),
        virtual_mic_name: VIRTUAL_MIC_NAME.to_owned(),
        settings: config.effective_settings(),
    })
    .map_err(|e| e.to_string())?;

    if !say(format_args!(
        "Running. Select \"{VIRTUAL_MIC_NAME}\" as microphone in your voice chat. \
         Processing delay: {:.1} ms. Ctrl+C stops.",
        engine.latency_ms()
    )) {
        return Ok(());
    }
    let started = Instant::now();
    let mut discard = Vec::new();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        engine.poll();
        // Nobody looks at the signal here; keep the taps from filling up.
        discard.clear();
        engine.read_input(&mut discard);
        discard.clear();
        engine.read_output(&mut discard);

        if let StreamState::Failed(message) = engine.state() {
            return Err(message);
        }
        let m = engine.meters();
        let heard = if m.active {
            say(format_args!(
                "in {:6.1} dBFS | out {:6.1} dBFS | gate {:4.1} | comp {:4.1} | de-ess {:4.1} | limit {:4.1} | voice {:3.0} %",
                m.input_peak_db,
                m.output_peak_db,
                m.gate_db,
                m.compressor_db,
                m.deesser_db,
                m.limiter_db,
                m.voice * 100.0
            ))
        } else {
            say(format_args!("waiting for audio ..."))
        };
        if !heard {
            return Ok(());
        }
        if seconds.is_some_and(|s| started.elapsed() >= Duration::from_secs(s)) {
            return Ok(());
        }
    }
}

/// Runs a recording through the chain, for comparing settings on the same
/// material.
pub fn process(config: &Config, input: &Path, output: &Path) -> Result<(), String> {
    let mut reader =
        hound::WavReader::open(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let spec = reader.spec();
    if spec.sample_rate != SAMPLE_RATE {
        return Err(format!(
            "{}: the recording has {} Hz, but {SAMPLE_RATE} Hz is needed",
            input.display(),
            spec.sample_rate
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

    let mut chain = VoiceChain::new(SAMPLE_RATE as f32, &config.effective_settings());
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
            sample_rate: SAMPLE_RATE,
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
