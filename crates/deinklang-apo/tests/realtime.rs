//! Proof that processing does not touch the allocator once a stream runs.
//!
//! The audio engine calls the object on a realtime thread, where a trip to
//! the allocator can mean waiting for a lock another thread holds. This
//! test binary replaces the allocator with one that counts, per thread,
//! and runs the object the way the engine does.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use deinklang_apo::processing::{Core, Format};
use deinklang_dsp::{Calibration, Macros};
use deinklang_windows::{Block, Control, Mode, State};

thread_local! {
    /// Allocations and reallocations made by this thread.
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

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

const STEREO_48K: Format = Format {
    float: true,
    bytes_per_sample: 4,
    valid_bits: 32,
    channels: 2,
    rate: 48_000.0,
};

/// Ten milliseconds of stereo, the size the audio engine works in.
const BLOCK: usize = 480 * 2;

fn chain(denoise: bool) -> Control {
    let mut settings = Macros::default().to_settings(&Calibration::default());
    settings.denoise.enabled = denoise;
    Control {
        mode: Mode::Chain,
        original: false,
        settings,
    }
}

/// The same with the leveller switched on. Without the noise suppression
/// it keeps the network running to hear whether somebody speaks.
fn levelled(denoise: bool) -> Control {
    let mut control = chain(denoise);
    control.settings.leveller.enabled = true;
    control
}

/// How many allocations `blocks` blocks of noise through `core` cost this
/// thread.
fn allocations_while_processing(core: &mut Core, buffer: &mut [f32], blocks: usize) -> usize {
    let mut seed = 1_u32;
    let before = ALLOCATIONS.get();
    for _ in 0..blocks {
        for sample in buffer.iter_mut() {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *sample = (seed >> 8) as f32 / (1 << 24) as f32 - 0.5;
        }
        core.process(buffer);
    }
    ALLOCATIONS.get() - before
}

#[test]
fn a_running_stream_does_not_allocate() {
    std::thread::spawn(|| {
        let block = Block::in_memory(&chain(true));
        let mut core = Core::new(Some(block));
        core.lock(&STEREO_48K, 480, 1).unwrap();
        let mut buffer = vec![0.0_f32; BLOCK];

        // The first block warms the thread up; that may allocate, once.
        allocations_while_processing(&mut core, &mut buffer, 1);
        assert_eq!(allocations_while_processing(&mut core, &mut buffer, 500), 0);
        // The chain did run: this is not the count of doing nothing.
        assert_eq!(block.status().state, State::Chain);
    })
    .join()
    .unwrap();
}

/// At another rate than 48 kHz the noise suppression converts the rate
/// there and back, with filters and a queue of its own. All of that is
/// allocated with the stream as well: from 16 kHz, where a sample in makes
/// three for the network, to 192 kHz, where four make one.
#[test]
fn a_running_stream_at_another_rate_does_not_allocate() {
    for rate in [16_000.0_f32, 44_100.0, 192_000.0] {
        std::thread::spawn(move || {
            let block = Block::in_memory(&chain(true));
            let mut core = Core::new(Some(block));
            let frames = rate as u32 / 100;
            core.lock(&Format { rate, ..STEREO_48K }, frames, 1)
                .unwrap();
            let mut buffer = vec![0.0_f32; frames as usize * 2];

            // The first block warms the thread up; that may allocate, once.
            allocations_while_processing(&mut core, &mut buffer, 1);
            assert_eq!(
                allocations_while_processing(&mut core, &mut buffer, 500),
                0,
                "{rate} Hz"
            );
            assert_eq!(block.status().state, State::Chain);

            // Switching the noise suppression off and on again, in blocks
            // that line up with nothing.
            let mut odd = vec![0.0_f32; 333 * 2];
            assert!(block.write_control(&chain(false)));
            assert_eq!(allocations_while_processing(&mut core, &mut odd, 200), 0);
            assert!(block.write_control(&chain(true)));
            assert_eq!(allocations_while_processing(&mut core, &mut odd, 200), 0);
            assert_eq!(block.status().state, State::Chain);
        })
        .join()
        .unwrap();
    }
}

#[test]
fn switching_the_noise_suppression_on_in_a_running_stream_does_not_allocate() {
    std::thread::spawn(|| {
        // The stream starts in probe mode, with the noise suppression off
        // in the settings: nothing has asked for it yet.
        let mut control = chain(false);
        control.mode = Mode::Probe;
        let block = Block::in_memory(&control);
        let mut core = Core::new(Some(block));
        core.lock(&STEREO_48K, 480, 1).unwrap();
        let mut buffer = vec![0.0_f32; BLOCK];
        allocations_while_processing(&mut core, &mut buffer, 1);
        assert_eq!(allocations_while_processing(&mut core, &mut buffer, 50), 0);

        // Blocks that do not line up with the network's frames of 480.
        let mut odd = vec![0.0_f32; 441 * 2];
        assert!(block.write_control(&chain(false)));
        assert_eq!(allocations_while_processing(&mut core, &mut odd, 50), 0);
        assert!(block.write_control(&chain(true)));
        assert_eq!(allocations_while_processing(&mut core, &mut odd, 200), 0);
        assert!(block.write_control(&chain(false)));
        assert_eq!(allocations_while_processing(&mut core, &mut odd, 200), 0);
    })
    .join()
    .unwrap();
}

/// The same at other rates, each on a thread of its own that has never
/// run the noise suppression. A stream that starts with it on would hide
/// a missing warm-up in its first block, where allocating is allowed;
/// this one first meets the network many blocks later.
#[test]
fn switching_the_noise_suppression_on_at_another_rate_does_not_allocate() {
    for rate in [8_000.0_f32, 44_100.0, 96_000.0] {
        std::thread::spawn(move || {
            let mut control = chain(false);
            control.mode = Mode::Probe;
            let block = Block::in_memory(&control);
            let mut core = Core::new(Some(block));
            let frames = rate as u32 / 100;
            core.lock(&Format { rate, ..STEREO_48K }, frames, 1)
                .unwrap();
            let mut buffer = vec![0.0_f32; frames as usize * 2];
            allocations_while_processing(&mut core, &mut buffer, 1);
            assert_eq!(
                allocations_while_processing(&mut core, &mut buffer, 50),
                0,
                "{rate} Hz"
            );

            let mut odd = vec![0.0_f32; 333 * 2];
            assert!(block.write_control(&chain(false)));
            assert_eq!(
                allocations_while_processing(&mut core, &mut odd, 50),
                0,
                "{rate} Hz"
            );
            assert!(block.write_control(&chain(true)));
            assert_eq!(
                allocations_while_processing(&mut core, &mut odd, 200),
                0,
                "{rate} Hz"
            );
            assert_eq!(block.status().state, State::Chain);
            assert!(block.write_control(&chain(false)));
            assert_eq!(
                allocations_while_processing(&mut core, &mut odd, 200),
                0,
                "{rate} Hz"
            );
        })
        .join()
        .unwrap();
    }
}

#[test]
fn a_running_stream_with_the_leveller_does_not_allocate() {
    for rate in [16_000.0_f32, 44_100.0, 48_000.0, 192_000.0] {
        for denoise in [true, false] {
            std::thread::spawn(move || {
                let block = Block::in_memory(&levelled(denoise));
                let mut core = Core::new(Some(block));
                let frames = rate as u32 / 100;
                core.lock(&Format { rate, ..STEREO_48K }, frames, 1)
                    .unwrap();
                let mut buffer = vec![0.0_f32; frames as usize * 2];

                // The first block warms the thread up; that may allocate, once.
                allocations_while_processing(&mut core, &mut buffer, 1);
                assert_eq!(
                    allocations_while_processing(&mut core, &mut buffer, 500),
                    0,
                    "{rate} Hz, noise suppression {denoise}"
                );
                assert_eq!(block.status().state, State::Chain);
            })
            .join()
            .unwrap();
        }
    }
}

/// The leveller switched on in a stream that has run without it and
/// without the noise suppression: the first time the network is asked,
/// many blocks after the first.
#[test]
fn switching_the_leveller_on_in_a_running_stream_does_not_allocate() {
    for rate in [8_000.0_f32, 44_100.0, 48_000.0, 96_000.0] {
        std::thread::spawn(move || {
            let mut control = chain(false);
            control.mode = Mode::Probe;
            let block = Block::in_memory(&control);
            let mut core = Core::new(Some(block));
            let frames = rate as u32 / 100;
            core.lock(&Format { rate, ..STEREO_48K }, frames, 1)
                .unwrap();
            let mut buffer = vec![0.0_f32; frames as usize * 2];
            allocations_while_processing(&mut core, &mut buffer, 1);
            assert_eq!(
                allocations_while_processing(&mut core, &mut buffer, 50),
                0,
                "{rate} Hz"
            );

            // Blocks that line up with nothing, and every way from one
            // pair of switches to another.
            let mut odd = vec![0.0_f32; 333 * 2];
            for (step, control) in [
                chain(false),
                levelled(false),
                levelled(true),
                levelled(false),
                chain(false),
                levelled(true),
                chain(true),
                levelled(false),
            ]
            .iter()
            .enumerate()
            {
                assert!(block.write_control(control));
                assert_eq!(
                    allocations_while_processing(&mut core, &mut odd, 200),
                    0,
                    "{rate} Hz, step {step}"
                );
                assert_eq!(block.status().state, State::Chain);
            }
        })
        .join()
        .unwrap();
    }
}

/// Every way between chain, probe, the untouched audio and the original,
/// also in the middle of a fade: starting the chain anew must not allocate,
/// and that is what a stage of it that gets memory of its own would do.
#[test]
fn switching_modes_in_a_running_stream_does_not_allocate() {
    for rate in [8_000.0_f32, 44_100.0, 48_000.0, 192_000.0] {
        std::thread::spawn(move || {
            let with = |mode, original| Control {
                mode,
                original,
                ..levelled(true)
            };
            let block = Block::in_memory(&with(Mode::Bypass, false));
            let mut core = Core::new(Some(block));
            let frames = rate as u32 / 100;
            core.lock(&Format { rate, ..STEREO_48K }, frames, 1)
                .unwrap();
            let mut buffer = vec![0.0_f32; frames as usize * 2];
            allocations_while_processing(&mut core, &mut buffer, 1);
            for (step, (mode, original, blocks)) in [
                (Mode::Chain, false, 60),
                (Mode::Bypass, false, 1),
                (Mode::Chain, false, 60),
                (Mode::Bypass, false, 10),
                (Mode::Chain, true, 60),
                (Mode::Probe, true, 10),
                (Mode::Chain, true, 600),
                (Mode::Chain, false, 10),
            ]
            .into_iter()
            .enumerate()
            {
                assert!(block.write_control(&with(mode, original)));
                block.beat_as_service();
                assert_eq!(
                    allocations_while_processing(&mut core, &mut buffer, blocks),
                    0,
                    "{rate} Hz, step {step}"
                );
            }
            assert_eq!(block.status().state, State::Chain);
        })
        .join()
        .unwrap();
    }
}

#[test]
fn measuring_frames_for_the_calibration_never_allocates() {
    use deinklang_dsp::calibration::FrameMeter;
    for rate in deinklang_dsp::SAMPLE_RATES {
        let mut meter = FrameMeter::new(rate as f32);
        let before = ALLOCATIONS.get();
        let mut frames = 0;
        for sample in 0..rate {
            let sample = if sample % 1_000 == 0 { f32::NAN } else { 0.1 };
            frames += usize::from(meter.push(sample).is_some());
        }
        assert_eq!(ALLOCATIONS.get() - before, 0, "{rate} Hz");
        assert!(frames >= 49, "{frames} frames at {rate} Hz");
    }
}

#[test]
fn a_second_stream_on_a_thread_that_is_warm_never_allocates() {
    std::thread::spawn(|| {
        let block = Block::in_memory(&chain(true));
        let mut buffer = vec![0.0_f32; BLOCK];
        let mut first = Core::new(Some(block));
        first.lock(&STEREO_48K, 480, 1).unwrap();
        allocations_while_processing(&mut first, &mut buffer, 1);

        // Locking allocates, as it may; the first block then does not.
        let mut second = Core::new(Some(block));
        second.lock(&STEREO_48K, 480, 1).unwrap();
        assert_eq!(
            allocations_while_processing(&mut second, &mut buffer, 100),
            0
        );
    })
    .join()
    .unwrap();
}

#[test]
fn without_the_warm_up_the_first_frame_would_allocate() {
    // What the warm-up is there for: a thread that has never run the noise
    // suppression pays for it on the first frame of 480 samples. If this
    // ever stops being true, the warm-up can go.
    std::thread::spawn(|| {
        use deinklang_dsp::denoise::{DenoiseSettings, Denoiser};
        let mut denoiser = Denoiser::new(48_000.0, &DenoiseSettings::default()).unwrap();
        let before = ALLOCATIONS.get();
        for _ in 0..479 {
            denoiser.process(0.1);
        }
        assert_eq!(ALLOCATIONS.get() - before, 0);
        denoiser.process(0.1);
        assert!(ALLOCATIONS.get() - before > 0);
    })
    .join()
    .unwrap();
}

/// What the instances settle among themselves in the block: who reports, that
/// one follows when the reporter stops, and what happens when somebody has
/// filled the whole block with something else.
#[test]
fn whatever_becomes_of_the_block_and_the_other_streams_nothing_is_allocated() {
    std::thread::spawn(|| {
        let words = deinklang_windows::block::zeroed();
        let block = Block::format(&words, &chain(false));
        let mut buffer = vec![0.0_f32; BLOCK];
        let mut cores = [(); 18].map(|()| Core::new(Some(block)));
        for core in &mut cores {
            // Two more than there are entries for.
            core.lock(&STEREO_48K, 480, 1).unwrap();
        }
        allocations_while_processing(&mut cores[0], &mut buffer, 1);
        for core in &mut cores {
            // Each stops in its turn, the first one as the reporter.
            assert_eq!(allocations_while_processing(core, &mut buffer, 30), 0);
        }
        assert!(block.status().entries.iter().all(Option::is_some));

        let mut seed = 7_u32;
        for round in 0..200 {
            for word in words.iter() {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                word.store(seed, std::sync::atomic::Ordering::Relaxed);
            }
            let core = &mut cores[round % 18];
            assert_eq!(allocations_while_processing(core, &mut buffer, 3), 0);
            assert!(buffer.iter().all(|sample| sample.is_finite()));

            // As good as never do these make settings that count, or a mode
            // there is. So the same nonsense once more, handed over the way
            // it is done: for the chain (2) and the probe (1).
            for (mode, state) in [(2, State::Chain), (1, State::Probe)] {
                let settings = std::array::from_fn(|at| {
                    words[at + round].load(std::sync::atomic::Ordering::Relaxed)
                });
                assert!(block.write_words(mode, seed, &settings));
                assert_eq!(allocations_while_processing(core, &mut buffer, 3), 0);
                assert!(buffer.iter().all(|sample| sample.is_finite()));
                assert_eq!(core.process(&mut buffer), Some(state), "round {round}");
            }
        }
    })
    .join()
    .unwrap();
}
