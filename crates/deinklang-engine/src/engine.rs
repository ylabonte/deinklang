//! Ties the voice chain to the platform's audio and gives the rest of the
//! program a thread-safe handle on it.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use deinklang_dsp::{Meters, Settings, VoiceChain};

use crate::SAMPLE_RATE;
use crate::backend::{self, AudioCallback, Error, StreamConfig, StreamState};
use crate::shared::{MeterSnapshot, Shared};

/// Pending parameter changes; only the newest one matters.
const SETTINGS_QUEUE: usize = 16;
/// Two seconds of audio for whoever looks at the signal (spectrum display,
/// calibration). If nobody reads, new samples are dropped.
const TAP_CAPACITY: usize = 2 * SAMPLE_RATE as usize;
/// Audio interfaces can pop when they wake up. For this long after the start
/// the chain is fed silence, so such a pop never reaches the voice chat.
const SETTLE_SAMPLES: usize = SAMPLE_RATE as usize / 4;

pub struct EngineConfig {
    /// Identifier of the microphone, or `None` for the system default.
    pub input: Option<String>,
    /// Name of the virtual microphone as shown in other programs.
    pub virtual_mic_name: String,
    pub settings: Settings,
}

/// The realtime half: owns the chain and is called by the platform layer.
struct Processor {
    chain: VoiceChain,
    settings: rtrb::Consumer<Settings>,
    shared: Arc<Shared>,
    input_tap: rtrb::Producer<f32>,
    output_tap: rtrb::Producer<f32>,
    /// Samples still to be replaced by silence after the start.
    settling: usize,
}

const SILENCE: [f32; 256] = [0.0; 256];

/// Combines the meters of two consecutive parts of one block, the first
/// `done` samples long and the second `len`.
fn merge(a: &Meters, b: &Meters, done: usize, len: usize) -> Meters {
    let total = (done + len).max(1) as f32;
    let mean = |x: f32, y: f32| (x * done as f32 + y * len as f32) / total;
    Meters {
        input_peak: a.input_peak.max(b.input_peak),
        input_power: mean(a.input_power, b.input_power),
        output_peak: a.output_peak.max(b.output_peak),
        output_power: mean(a.output_power, b.output_power),
        gate_db: a.gate_db.max(b.gate_db),
        compressor_db: a.compressor_db.max(b.compressor_db),
        deesser_db: a.deesser_db.max(b.deesser_db),
        limiter_db: a.limiter_db.max(b.limiter_db),
        voice: b.voice,
    }
}

fn tap(producer: &mut rtrb::Producer<f32>, samples: &[f32]) {
    let space = producer.slots().min(samples.len());
    if let Ok(chunk) = producer.write_chunk_uninit(space) {
        chunk.fill_from_iter(samples.iter().copied());
    }
}

impl AudioCallback for Processor {
    fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let mut newest = None;
        while let Ok(settings) = self.settings.pop() {
            newest = Some(settings);
        }
        if let Some(settings) = newest {
            self.chain.set_settings(&settings);
        }
        self.chain
            .set_bypass(self.shared.bypass.load(Ordering::Relaxed));

        let mut meters = Meters::default();
        let mut done = 0;
        while done < input.len() {
            // While settling, the chain runs on silence in small pieces
            // (nothing may be allocated here to hold a whole silent block).
            let (source, len) = if self.settling > 0 {
                let len = (input.len() - done).min(self.settling).min(SILENCE.len());
                self.settling -= len;
                (&SILENCE[..len], len)
            } else {
                (&input[done..], input.len() - done)
            };
            let part = self.chain.process(source, &mut output[done..done + len]);
            meters = merge(&meters, &part, done, len);
            done += len;
        }
        self.shared.publish(&meters);
        tap(&mut self.input_tap, input);
        tap(&mut self.output_tap, output);
    }
}

/// A running voice chain. Dropping it stops the audio and removes the
/// virtual microphone.
pub struct Engine {
    stream: backend::Stream,
    settings: rtrb::Producer<Settings>,
    /// Settings that did not fit into the queue yet.
    unsent: Option<Settings>,
    shared: Arc<Shared>,
    input_tap: rtrb::Consumer<f32>,
    output_tap: rtrb::Consumer<f32>,
    /// The parameters most recently handed over.
    current: Settings,
}

impl Engine {
    pub fn start(config: EngineConfig) -> Result<Self, Error> {
        let chain = VoiceChain::new(SAMPLE_RATE as f32, &config.settings);
        let current = config.settings;
        let shared = Arc::new(Shared::default());
        let (settings, settings_consumer) = rtrb::RingBuffer::new(SETTINGS_QUEUE);
        let (input_producer, input_tap) = rtrb::RingBuffer::new(TAP_CAPACITY);
        let (output_producer, output_tap) = rtrb::RingBuffer::new(TAP_CAPACITY);

        let stream = backend::open(
            StreamConfig {
                input: config.input,
                sample_rate: SAMPLE_RATE,
                virtual_mic_name: config.virtual_mic_name,
            },
            Box::new(Processor {
                chain,
                settings: settings_consumer,
                shared: shared.clone(),
                input_tap: input_producer,
                output_tap: output_producer,
                settling: SETTLE_SAMPLES,
            }),
        )?;

        Ok(Self {
            stream,
            settings,
            unsent: None,
            shared,
            input_tap,
            output_tap,
            current,
        })
    }

    /// Applies new parameters at the start of the next audio block.
    pub fn set_settings(&mut self, settings: &Settings) {
        // Only if the audio thread is stuck can the queue be full; then the
        // newest settings wait here and go out with the next call.
        self.unsent = self.settings.push(*settings).err().map(|_| *settings);
        self.current = *settings;
    }

    /// Call regularly (every frame of the user interface is fine): delivers
    /// settings that had to wait.
    pub fn poll(&mut self) {
        if let Some(settings) = self.unsent.take() {
            self.set_settings(&settings);
        }
    }

    /// Switches between the processed signal and the untouched original.
    pub fn set_bypass(&self, bypass: bool) {
        self.shared.bypass.store(bypass, Ordering::Relaxed);
    }

    pub fn bypass(&self) -> bool {
        self.shared.bypass.load(Ordering::Relaxed)
    }

    pub fn state(&self) -> StreamState {
        self.stream.state()
    }

    /// The extremes of all meters since the previous call.
    pub fn meters(&self) -> MeterSnapshot {
        self.shared.snapshot()
    }

    /// Delay the processing adds with the current parameters, in
    /// milliseconds (without the audio system's own buffering). Stages that
    /// are switched off do not delay.
    pub fn latency_ms(&self) -> f32 {
        self.current.latency_samples(SAMPLE_RATE as f32) as f32 * 1000.0 / SAMPLE_RATE as f32
    }

    /// Moves everything captured since the last call to the end of `into`:
    /// the raw microphone signal.
    pub fn read_input(&mut self, into: &mut Vec<f32>) {
        drain(&mut self.input_tap, into);
    }

    /// Like [`Self::read_input`], for the processed signal.
    pub fn read_output(&mut self, into: &mut Vec<f32>) {
        drain(&mut self.output_tap, into);
    }
}

fn drain(consumer: &mut rtrb::Consumer<f32>, into: &mut Vec<f32>) {
    if let Ok(chunk) = consumer.read_chunk(consumer.slots()) {
        let (first, second) = chunk.as_slices();
        into.extend_from_slice(first);
        into.extend_from_slice(second);
        chunk.commit_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deinklang_dsp::{Calibration, Macros};

    /// The realtime half with the other ends of its queues.
    struct Harness {
        processor: Processor,
        settings: rtrb::Producer<Settings>,
        shared: Arc<Shared>,
        input_tap: rtrb::Consumer<f32>,
        output_tap: rtrb::Consumer<f32>,
    }

    fn harness(settings: &Settings) -> Harness {
        let shared = Arc::new(Shared::default());
        let (producer, consumer) = rtrb::RingBuffer::new(SETTINGS_QUEUE);
        let (input_producer, input_tap) = rtrb::RingBuffer::new(4_096);
        let (output_producer, output_tap) = rtrb::RingBuffer::new(4_096);
        Harness {
            processor: Processor {
                chain: VoiceChain::new(SAMPLE_RATE as f32, settings),
                settings: consumer,
                shared: shared.clone(),
                input_tap: input_producer,
                output_tap: output_producer,
                settling: 0,
            },
            settings: producer,
            shared,
            input_tap,
            output_tap,
        }
    }

    fn defaults() -> Settings {
        Macros::default().to_settings(&Calibration::default())
    }

    #[test]
    fn processes_and_reports() {
        let mut h = harness(&defaults());
        let input = vec![0.25_f32; 512];
        let mut output = vec![0.0; 512];
        h.processor.process(&input, &mut output);

        let meters = h.shared.snapshot();
        assert!(meters.active);
        assert!((meters.input_peak_db - (-12.04)).abs() < 0.01);

        let mut seen = Vec::new();
        drain(&mut h.input_tap, &mut seen);
        assert_eq!(seen, input);
        seen.clear();
        drain(&mut h.output_tap, &mut seen);
        assert_eq!(seen, output);
    }

    #[test]
    fn newest_settings_win() {
        let mut h = harness(&defaults());
        let mut quiet = defaults();
        quiet.output_gain_db = -20.0;
        let mut loud = defaults();
        loud.output_gain_db = 3.0;
        h.settings.push(quiet).unwrap();
        h.settings.push(loud).unwrap();
        h.processor.process(&[0.0; 64], &mut [0.0; 64]);
        assert_eq!(h.processor.chain.settings().output_gain_db, 3.0);
    }

    #[test]
    fn switching_a_stage_reaches_the_chain() {
        let mut h = harness(&defaults());
        assert_eq!(h.processor.chain.latency_samples(), 960 + 119);
        let mut fast = defaults();
        fast.denoise.enabled = false;
        h.settings.push(fast).unwrap();
        h.processor.process(&[0.0; 64], &mut [0.0; 64]);
        assert_eq!(h.processor.chain.latency_samples(), 119);
    }

    #[test]
    fn a_full_tap_drops_samples_instead_of_blocking() {
        let mut h = harness(&defaults());
        for _ in 0..20 {
            h.processor.process(&[0.1; 512], &mut [0.0; 512]);
        }
        let mut seen = Vec::new();
        drain(&mut h.input_tap, &mut seen);
        assert_eq!(seen.len(), 4_096);
    }

    #[test]
    fn a_pop_at_the_start_is_swallowed() {
        // Without noise suppression, which would turn the test tone down.
        let settings = Macros {
            denoise: 0.0,
            ..Macros::default()
        }
        .to_settings(&Calibration::default());
        let mut h = harness(&settings);
        h.processor.settling = SETTLE_SAMPLES;
        // A full-scale burst right at the start, in blocks that do not line
        // up with the settling time.
        let mut output = vec![0.0; 1_000];
        let mut loudest = 0.0_f32;
        for _ in 0..SETTLE_SAMPLES / 1_000 {
            h.processor.process(&[1.0; 1_000], &mut output);
            loudest = output.iter().fold(loudest, |m, y| m.max(y.abs()));
        }
        assert_eq!(loudest, 0.0);
        assert_eq!(h.processor.settling, 0);
        // The meters describe what the chain processed: silence.
        assert!(h.shared.snapshot().input_peak_db < -100.0);

        // Afterwards the signal passes.
        let tone: Vec<f32> = (0..1_000)
            .map(|n| 0.1 * (std::f32::consts::TAU * 300.0 * n as f32 / 48_000.0).sin())
            .collect();
        for _ in 0..10 {
            h.processor.process(&tone, &mut output);
        }
        assert!(output.iter().any(|y| y.abs() > 0.05));
    }

    #[test]
    fn bypass_reaches_the_chain() {
        let mut h = harness(&defaults());
        h.shared.bypass.store(true, Ordering::Relaxed);
        let input = vec![0.2_f32; 4_800];
        let mut output = vec![0.0; 4_800];
        // Ten blocks: far longer than the fade into bypass.
        for _ in 0..10 {
            h.processor.process(&input, &mut output);
        }
        assert!((output[4_799] - 0.2).abs() < 1e-4);
    }
}
