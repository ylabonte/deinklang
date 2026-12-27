//! Ties the voice chain to the platform's audio and gives the rest of the
//! program a thread-safe handle on it.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use deinklang_dsp::denoise::{self, DenoiseSettings, Denoiser};
use deinklang_dsp::{Meters, Settings, VoiceChain};

use crate::SAMPLE_RATE;
use crate::backend::{self, AudioCallback, Error, Names, StreamConfig, StreamState};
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
    pub names: Names,
    pub settings: Settings,
}

thread_local! {
    /// Whether this thread has run the noise suppression's network before.
    /// The library behind it sets up its Fourier transform once per
    /// thread, on the first frame, and that allocates.
    static WARM: Cell<bool> = const { Cell::new(false) };
}

/// A noise suppression that is never heard. One frame through it in the
/// first block makes the audio thread ready for the network, so that
/// nothing is allocated when the chain comes to need it while audio runs:
/// when the noise suppression is switched on later, or the leveller, which
/// listens to the same network.
fn warmup() -> Option<Denoiser> {
    Denoiser::new(SAMPLE_RATE as f32, &DenoiseSettings::default())
}

/// The realtime half: owns the chain and is called by the platform layer.
struct Processor {
    chain: VoiceChain,
    warmup: Option<Denoiser>,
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
        leveller_db: a.leveller_db.max(b.leveller_db),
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
        if let Some(warmup) = &mut self.warmup
            && !WARM.get()
        {
            // One frame of the network: half its delay.
            for _ in 0..denoise::latency_samples(SAMPLE_RATE as f32) / 2 {
                warmup.process(0.0);
            }
            WARM.set(true);
        }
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
pub struct Engine<S = backend::Stream> {
    stream: S,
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
        Self::start_on(backend::open, config)
    }

    pub fn state(&self) -> StreamState {
        self.stream.state()
    }
}

impl<S> Engine<S> {
    /// Starts on the audio that `open` opens.
    fn start_on(
        open: impl FnOnce(StreamConfig, Box<dyn AudioCallback>) -> Result<S, Error>,
        config: EngineConfig,
    ) -> Result<Self, Error> {
        let chain = VoiceChain::new(SAMPLE_RATE as f32, &config.settings);
        let current = config.settings;
        let shared = Arc::new(Shared::default());
        let (settings, settings_consumer) = rtrb::RingBuffer::new(SETTINGS_QUEUE);
        let (input_producer, input_tap) = rtrb::RingBuffer::new(TAP_CAPACITY);
        let (output_producer, output_tap) = rtrb::RingBuffer::new(TAP_CAPACITY);

        let stream = open(
            StreamConfig {
                input: config.input,
                sample_rate: SAMPLE_RATE,
                names: config.names,
            },
            Box::new(Processor {
                chain,
                warmup: warmup(),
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
    use std::alloc::{GlobalAlloc, Layout, System};

    use super::*;
    use deinklang_dsp::{Calibration, Macros};

    thread_local! {
        /// Allocations and reallocations made by this thread.
        static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    }

    /// The allocator of the tests of this crate: the system's, counting
    /// what each thread asks of it.
    struct Counting;

    // SAFETY: hands every request on to the system allocator unchanged.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            ALLOCATIONS.set(ALLOCATIONS.get() + 1);
            // SAFETY: the caller's contract is passed on as it is.
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            // SAFETY: as above.
            unsafe { System.dealloc(pointer, layout) }
        }

        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            ALLOCATIONS.set(ALLOCATIONS.get() + 1);
            // SAFETY: as above.
            unsafe { System.realloc(pointer, layout, size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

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
                warmup: warmup(),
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

    /// The audio thread must not wait for the allocator. The network of
    /// the noise suppression allocates on the first frame a thread runs it
    /// on, and with the noise suppression off at the start that frame
    /// would come whenever it, or the leveller, is switched on.
    #[test]
    fn switching_the_network_on_while_audio_runs_does_not_allocate() {
        type Switch = fn(&mut Settings);
        let switches: [Switch; 2] = [
            |settings| settings.denoise.enabled = true,
            |settings| settings.leveller.enabled = true,
        ];
        for switch in switches {
            // On a thread that has never run the network.
            let allocated = std::thread::spawn(move || {
                let mut settings = defaults();
                settings.denoise.enabled = false;
                let mut h = harness(&settings);
                // A hiss, of which the network has an opinion.
                let mut dice = 1_u32;
                let input: [f32; 480] = std::array::from_fn(|_| {
                    dice = dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (dice >> 8) as f32 / (1 << 24) as f32 * 0.2 - 0.1
                });
                let mut output = [0.0_f32; 480];
                // The first block makes the thread ready, and may allocate.
                h.processor.process(&input, &mut output);
                let before = ALLOCATIONS.get();
                switch(&mut settings);
                h.settings.push(settings).unwrap();
                for _ in 0..50 {
                    h.processor.process(&input, &mut output);
                }
                // The network has run.
                assert!(h.shared.snapshot().voice > 0.0);
                ALLOCATIONS.get() - before
            })
            .join()
            .unwrap();
            assert_eq!(allocated, 0);
        }
    }

    #[test]
    fn the_meters_of_the_parts_of_a_block_are_combined() {
        // Every meter different in the two parts, and none like another.
        let first = Meters {
            input_peak: 0.5,
            input_power: 0.04,
            output_peak: 0.25,
            output_power: 0.02,
            gate_db: 1.0,
            compressor_db: 2.0,
            deesser_db: 3.0,
            limiter_db: 4.0,
            voice: 0.2,
            leveller_db: 5.0,
        };
        let second = Meters {
            input_peak: 0.125,
            input_power: 0.01,
            output_peak: 0.75,
            output_power: 0.08,
            gate_db: 11.0,
            compressor_db: 0.5,
            deesser_db: 13.0,
            limiter_db: 0.25,
            voice: 0.9,
            leveller_db: 15.0,
        };
        // The largest of what is a peak or a gain, the mean of the powers
        // by the lengths of the parts, and the newest word on the voice.
        let expected = Meters {
            input_peak: 0.5,
            input_power: 0.02,
            output_peak: 0.75,
            output_power: 0.06,
            gate_db: 11.0,
            compressor_db: 2.0,
            deesser_db: 13.0,
            limiter_db: 4.0,
            voice: 0.9,
            leveller_db: 15.0,
        };
        let merged = merge(&first, &second, 100, 200);
        assert!((merged.input_power - expected.input_power).abs() < 1e-7);
        assert!((merged.output_power - expected.output_power).abs() < 1e-7);
        assert_eq!(
            Meters {
                input_power: expected.input_power,
                output_power: expected.output_power,
                ..merged
            },
            expected
        );
        // The other way round the larger ones are in the first part.
        let merged = merge(&second, &first, 200, 100);
        assert_eq!(
            (merged.compressor_db, merged.limiter_db, merged.leveller_db),
            (2.0, 4.0, 15.0)
        );
        assert_eq!(merged.voice, 0.2);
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

    fn names() -> Names {
        Names {
            microphone: "A microphone".into(),
            capture: "What it records".into(),
        }
    }

    /// An engine whose audio is the callback itself, for calling it by hand.
    fn engine(settings: Settings) -> Engine<Box<dyn AudioCallback>> {
        let config = EngineConfig {
            input: Some("usb-mic".into()),
            names: names(),
            settings,
        };
        Engine::start_on(
            |stream, callback| {
                assert_eq!(stream.input.as_deref(), Some("usb-mic"));
                assert_eq!(stream.names, names());
                assert_eq!(stream.sample_rate, SAMPLE_RATE);
                Ok(callback)
            },
            config,
        )
        .unwrap()
    }

    /// Everything off, so that levels can be compared.
    fn plain() -> Settings {
        let mut settings = Settings::default();
        for stage in deinklang_dsp::Stage::ALL {
            settings.set_stage_enabled(stage, false);
        }
        settings
    }

    fn gain(db: f32) -> Settings {
        Settings {
            output_gain_db: db,
            ..plain()
        }
    }

    /// The highest output sample while the engine hears 0.1, after the
    /// silence at the start and every fade are over.
    fn output_peak(engine: &mut Engine<Box<dyn AudioCallback>>) -> f32 {
        let tone: Vec<f32> = (0..480)
            .map(|n| 0.1 * (std::f32::consts::TAU * 300.0 * n as f32 / 48_000.0).sin())
            .collect();
        let mut output = vec![0.0; 480];
        for _ in 0..100 {
            engine.stream.process(&tone, &mut output);
        }
        output.iter().fold(0.0, |m, y| m.max(y.abs()))
    }

    #[test]
    fn audio_that_does_not_open_is_an_error() {
        let refused = Error::Backend("refused".into());
        let started = Engine::<()>::start_on(
            |_, _| Err(refused.clone()),
            EngineConfig {
                input: None,
                names: names(),
                settings: plain(),
            },
        );
        assert_eq!(started.err(), Some(refused));
    }

    #[test]
    fn the_handle_controls_the_audio_thread() {
        let mut engine = engine(plain());
        let level = output_peak(&mut engine);
        assert!((level - 0.1).abs() < 2e-3, "{level}");

        engine.set_settings(&gain(6.0));
        let level = output_peak(&mut engine);
        assert!((level - 0.2).abs() < 4e-3, "{level}");

        assert!(!engine.bypass());
        engine.set_bypass(true);
        assert!(engine.bypass());
        let level = output_peak(&mut engine);
        assert!((level - 0.1).abs() < 2e-3, "{level}");
    }

    #[test]
    fn the_handle_shows_what_went_through() {
        let mut engine = engine(plain());
        assert!(!engine.meters().active);
        let input: Vec<f32> = (0..20_000).map(|n| (n % 100) as f32 / 200.0).collect();
        let mut output = vec![0.0; input.len()];
        engine.stream.process(&input, &mut output);

        assert!(engine.meters().active);
        // Appended to what is there, and handed out once.
        let mut seen = vec![7.0];
        engine.read_input(&mut seen);
        engine.read_input(&mut seen);
        assert_eq!(seen[0], 7.0);
        assert_eq!(seen[1..], input);
        let mut heard = Vec::new();
        engine.read_output(&mut heard);
        engine.read_output(&mut heard);
        assert_eq!(heard, output);
        // While the audio system settles there is silence, then the signal.
        let (settling, settled) = heard.split_at(SETTLE_SAMPLES);
        assert!(settling.iter().all(|y| *y == 0.0));
        assert!(settled.iter().any(|y| *y != 0.0));
    }

    #[test]
    fn settings_that_find_the_queue_full_are_delivered_later() {
        let mut engine = engine(plain());
        // The audio thread is stuck, and the controls keep moving.
        for _ in 0..SETTINGS_QUEUE + 3 {
            engine.set_settings(&gain(-20.0));
        }
        engine.set_settings(&gain(6.0));
        // Still stuck: trying again must not lose them.
        engine.poll();
        engine.poll();
        let level = output_peak(&mut engine);
        assert!((level - 0.01).abs() < 1e-3, "{level}");

        engine.poll();
        let level = output_peak(&mut engine);
        assert!((level - 0.2).abs() < 4e-3, "{level}");
    }

    #[test]
    fn settings_that_had_to_wait_do_not_come_back_over_newer_ones() {
        let mut engine = engine(plain());
        for _ in 0..SETTINGS_QUEUE {
            engine.set_settings(&gain(-20.0));
        }
        // No room for these: they wait.
        engine.set_settings(&gain(6.0));
        let level = output_peak(&mut engine);
        assert!((level - 0.01).abs() < 1e-3, "{level}");

        // There is room again, and the controls move before anyone polls.
        engine.set_settings(&gain(0.0));
        engine.poll();
        let level = output_peak(&mut engine);
        assert!((level - 0.1).abs() < 2e-3, "{level}");
    }

    #[test]
    fn the_delay_follows_the_settings() {
        // From the start, and with every change.
        let mut engine = engine(plain());
        assert_eq!(engine.latency_ms(), 0.0);
        engine.set_settings(&defaults());
        assert!((engine.latency_ms() - 1_079.0 / 48.0).abs() < 1e-3);
        engine.set_settings(&plain());
        assert_eq!(engine.latency_ms(), 0.0);
    }
}
