use std::cell::{RefCell, RefMut};
use std::io::ErrorKind;
use std::sync::atomic::Ordering;

use deinklang_apo_setup::plan::Slot;
use deinklang_apo_setup::selftest::{Reached, Reaches, StreamMode};
use deinklang_dsp::calibration::judge;
use deinklang_dsp::util::lin_to_db;
use deinklang_service::config::{Config, OnClose};
use deinklang_service::core::{Core, Report};
use deinklang_service::hub::Hub;
use deinklang_service::link::{Link, Local};
use deinklang_service::proto::{self, Lifetime, ProcessorTrouble, Request, Unread};
use deinklang_service::wizard::Phase;
use deinklang_windows::block::{State, zeroed};
use deinklang_windows::instance::{Instance, Stream};

use super::*;
use crate::scripted::{
    BUILD, ENDPOINT, OURS, Scripted, World, block, endpoint, healthy, slots, stream, whole,
};

thread_local! {
    /// What was logged on this thread, which is that of one test.
    static LOGGED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct Log;

impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        LOGGED.with_borrow_mut(|lines| lines.push(record.args().to_string()));
    }

    fn flush(&self) {}
}

/// An audio side in its world, and the test's hand in that.
struct Bench {
    effect: Effect<Scripted>,
    world: Scripted,
}

impl Bench {
    fn new() -> Self {
        // Every test but the first finds it in place.
        let _ = log::set_logger(&Log);
        log::set_max_level(log::LevelFilter::Warn);
        LOGGED.take();
        let world = Scripted::new();
        let effect = Effect::new(world.clone(), Some(BUILD));
        Self { effect, world }
    }

    /// One that was started and has found everything in place.
    fn started() -> Self {
        let mut bench = Self::new();
        bench.effect.start(None, &settings(3.0));
        assert_eq!(bench.effect.state(), AudioState::Ready);
        bench
    }

    fn world(&self) -> RefMut<'_, World> {
        self.world.0.borrow_mut()
    }

    fn block(&self) -> Block<'static> {
        self.world().block.unwrap().unwrap()
    }

    /// Something changes, and is looked at at once.
    fn when(&mut self, change: impl FnOnce(&mut Seen)) -> AudioState {
        change(self.world().seen());
        self.effect.poll();
        self.effect.state()
    }

    /// Time passes, looked at every tenth of a second. `meanwhile` is what
    /// happens before each look.
    fn pass(&mut self, tenths: u32, mut meanwhile: impl FnMut(&mut World)) -> AudioState {
        for _ in 0..tenths {
            let mut world = self.world();
            world.now += Duration::from_millis(100);
            meanwhile(&mut world);
            drop(world);
            self.effect.poll();
        }
        self.effect.state()
    }

    /// What the effect is told.
    fn told(&self) -> Control {
        self.block().read_control().unwrap().1
    }

    fn last_recording(&self) -> Option<Recording> {
        self.world().recorded.last().cloned().flatten()
    }
}

/// The registry value of the stream slot.
const STREAM: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5";

/// Something that happens to the machine.
type Change = fn(&mut Seen);

fn settings(gain: f32) -> Settings {
    Settings {
        input_gain_db: gain,
        ..Settings::default()
    }
}

fn failed(trouble: ProcessorTrouble) -> AudioState {
    AudioState::Failed(trouble.into())
}

/// A tenth of a second of audio goes through.
fn run(instance: &mut Instance, state: State) {
    instance.begin(4_800);
    instance.finish(4_800, state);
}

#[test]
fn before_anything_was_seen_nothing_is_claimed_or_touched() {
    let mut bench = Bench::new();
    let seen = bench.world().seen.take();
    assert_eq!(bench.effect.state(), AudioState::Connecting);
    bench.effect.start(None, &settings(3.0));
    bench.effect.listen(true);
    assert_eq!(bench.effect.state(), AudioState::Connecting);
    assert_eq!(bench.effect.inputs(), None);
    assert_eq!(bench.effect.processed(), None);
    assert_eq!(bench.effect.reach(), Reach::Every);
    assert_eq!(bench.effect.rate(), SAMPLE_RATE);
    assert_eq!(bench.effect.meters(), None);
    let (mut frames, mut samples) = (Vec::new(), Vec::new());
    bench.effect.read_frames(&mut frames);
    bench.effect.read_output(&mut samples);
    assert!(frames.is_empty() && samples.is_empty());
    assert!(bench.world().mapped.is_empty() && bench.world().recorded.is_empty());

    bench.world().seen = seen;
    bench.effect.poll();
    assert_eq!(bench.effect.state(), AudioState::Ready);
}

#[test]
fn settings_are_written_at_the_start_and_with_every_change() {
    let mut bench = Bench::new();
    assert_eq!(bench.told().mode, Mode::Probe);
    // Whichever microphone was chosen on another system: here it is the one
    // the effect is on.
    bench.effect.start(Some("usb-mic"), &settings(3.0));
    let mut expected = Control {
        mode: Mode::Chain,
        original: false,
        settings: settings(3.0),
    };
    assert_eq!(bench.told(), expected);
    // One that is damaged is made anew with them.
    assert_eq!(bench.world().mapped, [(1, expected)]);

    bench.effect.set_settings(&settings(4.0));
    expected.settings = settings(4.0);
    assert_eq!(bench.told(), expected);
    bench.effect.set_bypass(true);
    expected.original = true;
    assert_eq!(bench.told(), expected);
    bench.effect.start(None, &settings(5.0));
    expected.settings = settings(5.0);
    assert_eq!(bench.told(), expected);
    bench.effect.set_bypass(false);
    expected.original = false;
    assert_eq!(bench.told(), expected);
}

#[test]
fn every_control_of_the_simple_view_reaches_the_block() {
    let turn: [fn(&mut Config); 7] = [
        |config| config.macros.denoise = 0.9,
        |config| config.macros.deess = 0.9,
        |config| config.macros.density = 0.9,
        |config| config.macros.levelling_db = 9.0,
        |config| config.macros.warmth = 0.9,
        |config| config.macros.presence = 0.9,
        |config| config.macros.air = 0.9,
    ];
    for (number, turn) in turn.into_iter().enumerate() {
        let mut bench = Bench::new();
        let mut config = Config::default();
        bench.effect.start(None, &config.effective_settings());
        let before = bench.told().settings;
        turn(&mut config);
        bench.effect.set_settings(&config.effective_settings());
        assert_ne!(bench.told().settings, before, "{number}");
        assert_eq!(bench.told().settings, config.effective_settings());
    }
}

#[test]
fn what_others_write_is_put_right_within_a_second() {
    let mut bench = Bench::started();
    let ours = bench.told();
    let theirs = Control {
        mode: Mode::Bypass,
        original: true,
        settings: settings(-30.0),
    };
    bench.pass(1, |_| {});
    assert!(bench.block().write_control(&theirs));
    bench.pass(10, |_| {});
    assert_eq!(bench.told(), ours);
    // Nothing is written that is there already, so streams have nothing to
    // take in.
    let sequence = bench.block().sequence();
    bench.pass(50, |_| {});
    bench.effect.set_settings(&settings(3.0));
    assert_eq!(bench.block().sequence(), sequence);
}

#[test]
fn settings_that_others_kept_out_are_written_with_the_next_look() {
    let mut bench = Bench::started();
    let now = bench.world().now;
    bench.effect.settings = settings(4.0);
    let new = bench.effect.control(Mode::Chain);
    // The block's own tests have writers that get in each other's way. When
    // that happens is up to the system, so here it is said.
    let held = bench.effect.held.as_mut().unwrap();
    held.look_at = now;
    held.keep_with(&new, now, |_| false);
    assert_eq!(bench.told().settings, settings(3.0));
    bench.pass(1, |_| {});
    assert_eq!(bench.told(), new);
}

#[test]
fn numbers_out_of_their_range_are_not_written_again_and_again() {
    let mut bench = Bench::started();
    let mut wild = settings(f32::NAN);
    wild.output_gain_db = 1.0e30;
    bench.effect.set_settings(&wild);
    let sequence = bench.block().sequence();
    bench.pass(30, |_| {});
    assert_eq!(bench.block().sequence(), sequence);
}

#[test]
fn a_block_that_somebody_spoils_is_opened_anew() {
    let mut bench = Bench::new();
    let words = Box::leak(zeroed());
    let ours = Control {
        mode: Mode::Chain,
        original: false,
        settings: settings(3.0),
    };
    bench.world().block = Some(Ok(Block::format(words, &ours)));
    bench.effect.start(None, &settings(3.0));
    words[0].store(0, Ordering::Relaxed);
    // Found within a second, and mended by whoever opens it, which takes a
    // moment.
    bench.world().block = None;
    assert_eq!(bench.pass(11, |_| {}), AudioState::Connecting);
    assert!(!bench.world().is_open());
    bench.world().block = Some(Ok(block()));
    let state = bench.pass(1, |_| {});
    assert_eq!(state, AudioState::Ready);
    assert!(bench.world().mapped.iter().all(|asked| *asked == (1, ours)));
    assert_eq!(bench.told(), ours);
}

#[test]
fn the_service_beats_as_often_as_it_is_asked() {
    let mut bench = Bench::started();
    let mut last = bench.block().service_beat();
    for _ in 0..5 {
        bench.pass(1, |world| world.now += Duration::from_millis(900));
        let beat = bench.block().service_beat();
        assert_ne!(beat, last);
        last = beat;
    }
}

const LEFT_BEHIND: Installation = Installation::Unfinished {
    older_kept: false,
    newer: false,
};

#[test]
fn whoever_is_not_in_charge_writes_nothing_and_holds_nothing() {
    let not_claimed = AudioState::Failed(deinklang_engine::Error::AlreadyRunning.into());
    let cases: [(Change, AudioState); 7] = [
        (|seen| seen.claimed = false, not_claimed),
        (
            |seen| seen.session_active = false,
            failed(ProcessorTrouble::OtherUser),
        ),
        (
            |seen| seen.installation = Installation::Nothing,
            AudioState::NotAttached,
        ),
        (
            |seen| seen.installation = Installation::Changing,
            AudioState::Connecting,
        ),
        (
            |seen| seen.installation = LEFT_BEHIND,
            failed(ProcessorTrouble::Incomplete),
        ),
        (
            |seen| seen.installation = Installation::Unreadable(Unread::Damaged),
            failed(ProcessorTrouble::Unreadable(Unread::Damaged)),
        ),
        (
            |seen| {
                if let Installation::Whole(whole) = &mut seen.installation {
                    whole.block = Some(VERSION + 1);
                }
            },
            failed(ProcessorTrouble::Outdated),
        ),
    ];
    for (change, expected) in cases {
        // From the beginning.
        let mut bench = Bench::new();
        change(bench.world().seen());
        let (sequence, beat) = (bench.block().sequence(), bench.block().service_beat());
        bench.effect.listen(true);
        bench.effect.start(None, &settings(3.0));
        bench.pass(20, |_| {});
        assert_eq!(bench.effect.state(), expected);
        bench.effect.set_settings(&settings(4.0));
        bench.effect.set_bypass(true);
        bench.effect.leave(Leaving::Asked);
        let block = bench.block();
        assert_eq!(
            (block.sequence(), block.service_beat()),
            (sequence, beat),
            "{expected:?}"
        );
        assert!(bench.world().mapped.is_empty() && bench.world().recorded.is_empty());

        // And from the moment it is so.
        let mut bench = Bench::started();
        bench.effect.listen(true);
        assert!(bench.world().is_open() && bench.last_recording().is_some());
        let before = bench.world().seen().clone();
        assert_eq!(bench.when(change), expected);
        assert!(!bench.world().is_open() && bench.last_recording().is_none());
        assert_eq!(bench.effect.meters(), None);
        let sequence = bench.block().sequence();
        bench.effect.set_settings(&settings(4.0));
        bench.effect.leave(Leaving::Asked);
        assert_eq!(bench.block().sequence(), sequence, "{expected:?}");

        // What was set meanwhile counts once it is in charge again.
        let mut bench = Bench::started();
        bench.when(change);
        bench.effect.set_settings(&settings(4.0));
        assert_eq!(bench.when(|seen| *seen = before), AudioState::Ready);
        assert_eq!(bench.told().settings, settings(4.0));
    }
}

#[test]
fn an_effect_of_another_build_does_what_is_set_until_it_is_replaced() {
    let mut bench = Bench::started();
    let outdated = bench.when(|seen| {
        if let Installation::Whole(whole) = &mut seen.installation {
            whole.build = None;
        }
    });
    assert_eq!(outdated, failed(ProcessorTrouble::Outdated));
    bench.effect.set_settings(&settings(7.0));
    assert_eq!(bench.told().settings, settings(7.0));
    bench.effect.leave(Leaving::Asked);
    assert_eq!(bench.told().mode, Mode::Bypass);
}

#[test]
fn another_installation_is_begun_with_from_the_start() {
    let mut bench = Bench::started();
    bench.effect.listen(true);
    let first = bench.last_recording().unwrap();
    // The very same once more, between two looks: the file is another one.
    let new = block();
    bench.world().block = Some(Ok(new));
    assert_eq!(bench.when(|seen| seen.changes = 2), AudioState::Ready);
    assert_eq!(bench.told().settings, settings(3.0));
    let numbers: Vec<u32> = bench.world().mapped.iter().map(|(of, _)| *of).collect();
    assert_eq!(numbers, [1, 2]);
    let second = bench.last_recording().unwrap();
    assert_eq!(
        second,
        Recording {
            installation: 2,
            ..first
        }
    );
    // Asked for once each.
    bench.pass(5, |_| {});
    assert_eq!(bench.world().recorded.len(), 2);
}

#[test]
fn a_block_that_takes_its_time_holds_nothing_up() {
    let mut bench = Bench::new();
    let block = bench.world().block.take();
    bench.effect.start(None, &settings(3.0));
    assert_eq!(bench.pass(30, |_| {}), AudioState::Connecting);
    bench.effect.set_settings(&settings(4.0));
    bench.world().block = block;
    assert_eq!(bench.pass(1, |_| {}), AudioState::Ready);
    assert_eq!(bench.told().settings, settings(4.0));
}

#[test]
fn a_block_that_cannot_be_opened_is_tried_again_every_second() {
    let mut bench = Bench::new();
    let block = bench
        .world()
        .block
        .replace(Err(ErrorKind::PermissionDenied));
    bench.effect.start(None, &settings(3.0));
    let state = bench.effect.state();
    assert!(
        matches!(&state, AudioState::Failed(trouble)
            if *trouble == ProcessorTrouble::OutOfReach(
                std::io::Error::from(ErrorKind::PermissionDenied).to_string()).into()),
        "{state:?}"
    );
    bench.pass(25, |_| {});
    assert_eq!(bench.world().mapped.len(), 3);
    // Another try is under way: what is known is still the failure.
    bench.world().block = None;
    assert_eq!(bench.pass(10, |_| {}), state);
    bench.world().block = Some(Err(ErrorKind::NotFound));
    let incomplete = failed(ProcessorTrouble::Incomplete);
    assert_eq!(bench.pass(1, |_| {}), incomplete);
    bench.world().block = block;
    // Another installation does not wait for that.
    assert_eq!(bench.when(|seen| seen.changes = 2), AudioState::Ready);
}

#[test]
fn it_records_while_somebody_listens_and_the_microphone_is_there() {
    let mut bench = Bench::started();
    assert!(bench.world().recorded.is_empty(), "nobody listens");
    bench.effect.listen(true);
    let ours = Recording {
        installation: 1,
        endpoint: ENDPOINT.to_owned(),
        mode: StreamMode::Default,
    };
    assert_eq!(bench.world().recorded, [Some(ours.clone())]);
    bench.pass(30, |_| {});
    assert_eq!(bench.world().recorded.len(), 1, "asked for once");
    // Unplugged, and back.
    let endpoints = bench.world().seen().endpoints.clone();
    for gone in [
        Ok(vec![endpoint(1, Presence::Unplugged)]),
        Err("the service does not run".to_owned()),
    ] {
        bench.when(|seen| seen.endpoints = gone);
        assert_eq!(bench.last_recording(), None);
        bench.when(|seen| seen.endpoints = endpoints.clone());
        assert_eq!(bench.last_recording(), Some(ours.clone()));
    }
    bench.effect.listen(false);
    assert_eq!(bench.last_recording(), None);

    // In a way that goes through the effect.
    bench.when(|seen| {
        if let Installation::Whole(whole) = &mut seen.installation {
            whole.reaches = Some(Reaches {
                raw: Reached::Ran,
                ..Reaches::default()
            });
        }
    });
    bench.effect.listen(true);
    let mode = StreamMode::Raw;
    assert_eq!(bench.last_recording(), Some(Recording { mode, ..ours }));
}

#[test]
fn sound_that_begins_is_noticed_only_while_our_own_recording_brings_something() {
    let mut bench = Bench::started();
    bench.effect.listen(true);
    assert!(!bench.effect.wakes(), "nothing has arrived");
    bench.pass(1, |world| world.samples = vec![0.0; 4_800]);
    assert!(bench.effect.wakes());
    // Asked once a second only it still does.
    for _ in 0..3 {
        let mut world = bench.world();
        world.now += Duration::from_secs(1);
        world.samples = vec![0.0; 48_000];
        drop(world);
        bench.effect.poll();
        assert!(bench.effect.wakes());
    }
    // If the recording ends, somebody has to look.
    bench.pass(10, |_| {});
    assert!(!bench.effect.wakes());
}

#[test]
fn what_wakes_the_window_is_handed_to_our_own_recording() {
    let mut bench = Bench::new();
    let wake: Notify = Arc::new(|| ());
    bench.effect.wake_with(wake.clone());
    let handed_on = bench.world().wake.take();
    assert!(handed_on.is_some_and(|handed_on| Arc::ptr_eq(&handed_on, &wake)));
}

#[test]
fn the_spectrum_is_made_of_the_newest_two_seconds_at_most() {
    let mut bench = Bench::started();
    bench.effect.listen(true);
    let mut into = vec![9.0];
    bench.world().samples = vec![0.5; 3];
    bench.when(|seen| seen.recording = Hearing::Open { rate: 16_000 });
    assert_eq!(bench.effect.rate(), 16_000);
    bench.effect.read_output(&mut into);
    assert_eq!(into, [9.0, 0.5, 0.5, 0.5]);
    bench.effect.read_output(&mut into);
    assert_eq!(into.len(), 4, "handed out once");

    // Nobody takes them while only a calibration runs.
    let mut second = 0.0;
    bench.pass(50, |world| {
        second += 1.0;
        world.samples = vec![second; 1_600];
    });
    into.clear();
    bench.effect.read_output(&mut into);
    assert_eq!(into.len(), 32_000);
    assert_eq!((into[0], into[31_999]), (31.0, 50.0));

    // At another rate they would be a spectrum of something else.
    bench.world().samples = vec![0.5; 100];
    bench.effect.poll();
    bench.world().samples = vec![0.25; 10];
    bench.when(|seen| seen.recording = Hearing::Open { rate: 44_100 });
    into.clear();
    bench.effect.read_output(&mut into);
    assert_eq!(into, [0.25; 10]);
}

#[test]
fn the_rate_is_that_of_the_recording_or_what_the_effect_reports() {
    let mut bench = Bench::started();
    assert_eq!(bench.effect.rate(), SAMPLE_RATE, "nothing is known yet");
    let mut report = |rate| {
        let stream = Stream { rate, ..stream(1) };
        let mut instance = Instance::join(bench.block(), stream);
        run(&mut instance, State::Chain);
        drop(instance);
        bench.effect.poll();
        bench.effect.rate()
    };
    assert_eq!(report(44_100), 44_100);
    // Anybody can write there.
    for nonsense in [0, 1, u32::MAX] {
        assert_eq!(report(nonsense), SAMPLE_RATE);
    }
    assert_eq!(report(16_000), 16_000);
    bench.when(|seen| seen.recording = Hearing::Open { rate: 384_000 });
    assert_eq!(bench.effect.rate(), 384_000);
    bench.when(|seen| seen.recording = Hearing::Open { rate: 0 });
    assert_eq!(bench.effect.rate(), 16_000);
}

#[test]
fn the_meters_show_what_the_effect_measured_since_they_were_read() {
    let mut bench = Bench::started();
    let meters = Meters {
        input_peak: 0.5,
        input_power: 0.04,
        output_peak: 0.25,
        output_power: 0.01,
        gate_db: 1.0,
        compressor_db: 2.0,
        deesser_db: 3.0,
        limiter_db: 4.0,
        voice: 0.75,
        leveller_db: 5.0,
    };
    let mut instance = Instance::join(bench.block(), stream(1));
    instance.begin(480);
    instance.publish(&meters);
    instance.finish(480, State::Chain);
    let read = bench.effect.meters().unwrap();
    assert_eq!(read, MeterSnapshot::of(&meters, true));
    assert!((read.input_peak_db - lin_to_db(0.5)).abs() < 1e-4);
    let after = bench.effect.meters().unwrap();
    assert!(!after.active, "nothing moved since");
    assert_eq!(after.compressor_db, 0.0);
    // What stood there from before is no sound either.
    let mut late = Effect::new(bench.world.clone(), Some(BUILD));
    late.start(None, &settings(3.0));
    assert!(!late.meters().unwrap().active);
}

#[test]
fn another_program_that_records_is_told_from_our_own_recording() {
    let mut bench = Bench::started();
    let mut instance = Instance::join(bench.block(), stream(1));
    let state = bench.pass(5, |_| run(&mut instance, State::Chain));
    assert_eq!(state, AudioState::Ready, "nobody else records");
    bench.world().seen().others_recording = Some(true);
    let state = bench.pass(1, |_| run(&mut instance, State::Chain));
    assert_eq!(state, AudioState::Running);
    // It stops: the effect stands still a moment before that shows.
    bench.world().seen().others_recording = Some(false);
    assert_eq!(bench.pass(1, |_| {}), AudioState::Ready);

    // A program that cannot be processed, behind one that is.
    let mut second = Instance::join(bench.block(), stream(1));
    let state = bench.pass(1, |_| {
        run(&mut instance, State::Chain);
        run(&mut second, State::Faulted);
    });
    assert_eq!(state, failed(ProcessorTrouble::Faulted));
    drop(second);
    let state = bench.pass(1, |_| run(&mut instance, State::Chain));
    assert_eq!(state, AudioState::Ready);
}

#[test]
fn an_effect_that_windows_leaves_out_is_noticed_after_two_seconds() {
    let not_running = failed(ProcessorTrouble::NotRunning);
    // By our own recording, which delivers.
    let mut bench = Bench::started();
    bench.pass(50, |_| {});
    bench.effect.listen(true);
    let deliver = |world: &mut World| world.samples = vec![0.1; 4_800];
    bench.world().seen().recording = Hearing::Open { rate: 48_000 };
    assert_eq!(bench.pass(20, deliver), AudioState::Ready);
    assert_eq!(bench.pass(1, deliver), not_running);
    // Begun anew, it delivers for a moment and then nothing: that is the
    // microphone's fault.
    assert_eq!(bench.pass(1, deliver), not_running);
    assert_eq!(bench.pass(10, |_| {}), AudioState::Ready);
    // Looked at once a second it is still seen.
    let slowly = |world: &mut World| {
        world.now += Duration::from_millis(900);
        deliver(world);
    };
    assert_eq!(bench.pass(3, slowly), not_running);
    let mut instance = Instance::join(bench.block(), stream(1));
    let state = bench.pass(1, |world| {
        deliver(world);
        run(&mut instance, State::Chain);
    });
    assert_eq!(state, AudioState::Ready);

    // By another program's.
    let mut bench = Bench::started();
    bench.pass(50, |_| {});
    bench.world().seen().others_recording = Some(true);
    assert_eq!(bench.pass(20, |_| {}), AudioState::Ready);
    assert_eq!(bench.pass(1, |_| {}), not_running);
}

/// A tenth of a second in which our own recording delivers. The effect runs in
/// it if the block could be opened when it was asked for, as the effect's object
/// does it. `joined` is the instance, and for how many recordings that was done.
fn deliver(world: &mut World, joined: &mut (Option<Instance<'static>>, usize)) {
    let asked = world.recorded.len();
    if asked != joined.1 {
        let block = world.block.and_then(Result::ok);
        *joined = (block.map(|block| Instance::join(block, stream(1))), asked);
    }
    world.samples = vec![0.1; 4_800];
    if let Some(instance) = &mut joined.0 {
        run(instance, State::Chain);
    }
}

#[test]
fn a_recording_that_began_while_another_program_held_the_block_is_begun_anew() {
    let mut bench = Bench::new();
    let block = bench.world().block.take();
    bench.world().block = Some(Err(ErrorKind::PermissionDenied));
    bench.world().seen().recording = Hearing::Open { rate: 48_000 };
    bench.effect.start(None, &settings(3.0));
    bench.effect.listen(true);
    let mut joined = (None, 0);
    let state = bench.pass(450, |world| deliver(world, &mut joined));
    let out_of_reach = |state: &AudioState| {
        matches!(
            state,
            AudioState::Failed(proto::Trouble::Processor(ProcessorTrouble::OutOfReach(_)))
        )
    };
    assert!(out_of_reach(&state), "{state:?}");
    assert_eq!(bench.world().recorded.len(), 1, "nothing would come of it");

    // The other program lets go of it.
    bench.world().block = block;
    let mut complained = 0;
    for _ in 0..600 {
        let state = bench.pass(1, |world| deliver(world, &mut joined));
        complained += usize::from(state == failed(ProcessorTrouble::NotRunning));
    }
    assert_eq!(bench.effect.state(), AudioState::Ready);
    assert!(complained <= 2, "{complained}");
    let recorded = bench.world().recorded.clone();
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0], recorded[1]);
}

#[test]
fn a_recording_that_the_effect_is_left_out_of_for_good_is_begun_anew_less_and_less_often() {
    let mut bench = Bench::started();
    bench.world().seen().recording = Hearing::Open { rate: 48_000 };
    bench.effect.listen(true);
    let silent = |world: &mut World| world.samples = vec![0.1; 4_800];
    let not_running = failed(ProcessorTrouble::NotRunning);
    let mut begun = Vec::new();
    let mut known = bench.world().recorded.len();
    for tenth in 1..=12_000 {
        let state = bench.pass(1, silent);
        assert_eq!(state == not_running, tenth > 20, "{tenth}: {state:?}");
        let recorded = bench.world().recorded.len();
        if recorded != known {
            begun.push(tenth);
            known = recorded;
        }
    }
    let pauses: Vec<_> = begun.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(begun[0], 21, "when it is noticed");
    assert_eq!(pauses, [100, 200, 400, 800, 1_600, 3_000, 3_000]);

    // It runs, and is left out once more: that is noticed as if it was new.
    let mut instance = Instance::join(bench.block(), stream(1));
    bench.pass(5, |world| {
        silent(world);
        run(&mut instance, State::Chain);
    });
    for expected in [1, 1] {
        let before = bench.world().recorded.len();
        bench.pass(100, silent);
        assert_eq!(bench.world().recorded.len() - before, expected);
    }
}

#[test]
fn what_is_said_of_the_effect_stays_while_a_slow_microphone_is_opened_anew() {
    let mut bench = Bench::started();
    bench.world().seen().recording = Hearing::Open { rate: 48_000 };
    bench.effect.listen(true);
    let not_running = failed(ProcessorTrouble::NotRunning);
    // For how many tenths of a second nothing arrives after each new wish.
    let mut silent_for = 13;
    let (mut asked, mut pause) = (1, 0);
    let mut deliver = |world: &mut World, silent_for: u32| {
        if world.recorded.len() > asked {
            (asked, pause) = (world.recorded.len(), silent_for);
        }
        if pause == 0 {
            world.samples = vec![0.1; 4_800];
        }
        pause = pause.saturating_sub(1);
    };
    for tenth in 1..=400 {
        let state = bench.pass(1, |world| deliver(world, silent_for));
        assert_eq!(state == not_running, tenth > 20, "{tenth}: {state:?}");
        // Until it is there, somebody has to look.
        let wakes = !(31..=34).contains(&tenth);
        assert!(bench.effect.wakes() == wakes || tenth > 34, "{tenth}");
    }
    assert_eq!(bench.world().recorded.len(), 4);
    // One that brings nothing any more is not waited for without end.
    silent_for = u32::MAX;
    let state = bench.pass(400, |world| deliver(world, silent_for));
    assert_eq!(state, AudioState::Ready);

    // Nor is one that nobody wants any more.
    let mut bench = Bench::started();
    bench.world().seen().recording = Hearing::Open { rate: 48_000 };
    bench.effect.listen(true);
    let state = bench.pass(21, |world| world.samples = vec![0.1; 4_800]);
    assert_eq!(state, not_running);
    assert_eq!(bench.world().recorded.len(), 2, "begun anew");
    bench.effect.listen(false);
    assert_eq!(bench.pass(10, |_| {}), AudioState::Ready);
}

#[test]
fn nothing_is_begun_anew_where_that_would_not_help() {
    // Windows was told to run no effects.
    let mut bench = Bench::started();
    bench.world().seen().recording = Hearing::Open { rate: 48_000 };
    bench.world().seen().effects = Some(slots(&[(OURS, true)], true));
    bench.effect.listen(true);
    let state = bench.pass(300, |world| world.samples = vec![0.1; 4_800]);
    assert_eq!(state, failed(ProcessorTrouble::SwitchedOff));
    assert_eq!(bench.world().recorded.len(), 1);
    // Only another program records.
    let mut bench = Bench::started();
    bench.world().seen().others_recording = Some(true);
    let state = bench.pass(300, |_| {});
    assert_eq!(state, failed(ProcessorTrouble::NotRunning));
    assert!(bench.world().recorded.is_empty());
}

#[test]
fn a_computer_that_slept_is_not_taken_for_an_effect_that_does_not_run() {
    let mut bench = Bench::started();
    let mut instance = Instance::join(bench.block(), stream(1));
    bench.world().seen().others_recording = Some(true);
    let state = bench.pass(30, |_| run(&mut instance, State::Chain));
    assert_eq!(state, AudioState::Running);
    let state = bench.pass(1, |world| world.now += Duration::from_secs(3_600));
    assert_eq!(state, AudioState::Ready);
    assert_eq!(bench.pass(19, |_| {}), AudioState::Ready);
    let state = bench.pass(1, |_| run(&mut instance, State::Chain));
    assert_eq!(state, AudioState::Running);
}

#[test]
fn an_effect_that_runs_with_the_effects_switched_off_is_remembered() {
    let mut bench = Bench::started();
    let off = failed(ProcessorTrouble::SwitchedOff);
    let switched = |off| Some(slots(&[(OURS, true)], off));
    assert_eq!(bench.when(|seen| seen.effects = switched(true)), off);
    let mut instance = Instance::join(bench.block(), stream(1));
    assert_eq!(bench.pass(1, |_| {}), off, "it has begun, no more");
    let state = bench.pass(1, |_| run(&mut instance, State::Chain));
    assert_eq!(state, AudioState::Ready);
    assert_eq!(bench.pass(100, |_| {}), AudioState::Ready);
    // Not to be read for a moment, and still so afterwards.
    assert_eq!(bench.when(|seen| seen.effects = None), AudioState::Ready);
    let state = bench.when(|seen| seen.effects = switched(true));
    assert_eq!(state, AudioState::Ready);
    // Switched on and off again, that is to be seen anew.
    bench.when(|seen| seen.effects = switched(false));
    assert_eq!(bench.when(|seen| seen.effects = switched(true)), off);
    let mut instance = Instance::join(bench.block(), stream(1));
    let state = bench.pass(1, |_| run(&mut instance, State::Chain));
    assert_eq!(state, AudioState::Ready);
    // So it is with another installation, also if its effects are switched off
    // from the first look.
    assert_eq!(bench.when(|seen| seen.changes = 6), off);
    // And its switch is one of its own.
    bench.when(|seen| {
        seen.changes = 7;
        seen.effects = None;
    });
    let mut instance = Instance::join(bench.block(), stream(1));
    bench.pass(1, |_| run(&mut instance, State::Chain));
    assert_eq!(bench.when(|seen| seen.effects = switched(true)), off);
}

#[test]
fn an_effect_that_ran_until_it_was_switched_off_does_not_run_in_spite_of_that() {
    let off = failed(ProcessorTrouble::SwitchedOff);
    // Windows ends it with the switch, a little later, or with the recording.
    for goes_on in [0, 9, 50] {
        for (slot, value) in [(Slot::Stream, STREAM), (Slot::Endpoint, OURS)] {
            let mut bench = Bench::started();
            bench.when(|seen| {
                seen.others_recording = Some(true);
                if let Installation::Whole(whole) = &mut seen.installation {
                    whole.slot = Some(slot);
                }
                seen.effects = Some(slots(&[(value, true)], false));
            });
            let mut instance = Instance::join(bench.block(), stream(1));
            let state = bench.pass(30, |_| run(&mut instance, State::Chain));
            assert_eq!(state, AudioState::Running);
            let switched = Some(slots(&[(value, true)], true));
            assert_eq!(bench.when(|seen| seen.effects = switched), off);
            for tenth in 0..goes_on {
                let state = bench.pass(1, |_| run(&mut instance, State::Chain));
                assert_eq!(state, off, "{goes_on} {tenth}");
            }
            // The call ends, and nobody records for a minute. The next one is
            // not processed.
            drop(instance);
            for others in [false, true] {
                bench.when(|seen| seen.others_recording = Some(others));
                for tenth in 0..600 {
                    assert_eq!(bench.pass(1, |_| {}), off, "{goes_on} {others} {tenth}");
                }
            }
        }
    }

    // Nor is it proof if nobody looked for a while.
    let mut bench = Bench::started();
    let mut instance = Instance::join(bench.block(), stream(1));
    bench.pass(1, |_| run(&mut instance, State::Chain));
    let switched = Some(slots(&[(OURS, true)], true));
    assert_eq!(bench.when(|seen| seen.effects = switched.clone()), off);
    bench.pass(1, |world| {
        world.now += Duration::from_millis(1_800);
        run(&mut instance, State::Chain);
    });
    assert_eq!(bench.pass(10, |_| {}), off);

    // Nor what already ran when this program started, or when the block could
    // be opened at last.
    for opens_late in [false, true] {
        let mut bench = Bench::new();
        bench.world().seen().effects = switched.clone();
        let mut instance = Instance::join(bench.block(), stream(1));
        let block = bench.world().block;
        if opens_late {
            bench.world().block = None;
        }
        bench.effect.start(None, &settings(3.0));
        bench.pass(5, |_| run(&mut instance, State::Chain));
        bench.world().block = block;
        let state = bench.pass(50, |_| run(&mut instance, State::Chain));
        assert_eq!(state, off, "{opens_late}");
    }

    // One that did run in spite of it can stop doing so. Our own recording
    // shows that as well.
    let mut bench = Bench::started();
    bench.when(|seen| seen.effects = switched);
    let mut instance = Instance::join(bench.block(), stream(1));
    let state = bench.pass(30, |_| run(&mut instance, State::Chain));
    assert_eq!(state, AudioState::Ready);
    let state = bench.pass(30, |world| world.samples = vec![0.1; 4_800]);
    assert_eq!(state, off);
}

#[test]
fn quitting_gives_the_microphone_back_and_the_end_of_the_session_does_not() {
    for (why, original, mode) in [
        (Leaving::Asked, false, Mode::Bypass),
        (Leaving::Asked, true, Mode::Bypass),
        (Leaving::SessionEnds, false, Mode::Chain),
        (Leaving::SessionEnds, true, Mode::Chain),
    ] {
        let mut bench = Bench::started();
        bench.effect.set_bypass(original);
        assert_eq!(bench.told().original, original);
        bench.effect.listen(true);
        let sequence = bench.block().sequence();
        bench.effect.leave(why);
        let told = bench.told();
        assert_eq!(told.mode, mode);
        assert_eq!(told.settings, settings(3.0));
        // Whoever was comparing does not any more.
        assert!(!told.original, "{why:?}");
        if why == Leaving::SessionEnds && !original {
            assert_eq!(bench.block().sequence(), sequence, "nothing is written");
        }
        assert!(!bench.world().is_open());
        assert_eq!(bench.last_recording(), None);

        // That was the last word.
        let (sequence, beat) = (bench.block().sequence(), bench.block().service_beat());
        bench.pass(20, |_| {});
        bench.effect.set_settings(&settings(9.0));
        bench.effect.listen(true);
        let block = bench.block();
        assert_eq!((block.sequence(), block.service_beat()), (sequence, beat));
        assert!(!bench.world().is_open() && bench.last_recording().is_none());
    }
}

#[test]
fn closing_the_window_while_the_original_is_heard_writes_once() {
    // Twice would be the processed voice for as long as it takes to save, in
    // between two stretches of the untouched one.
    for (on_close, mode) in [
        (OnClose::Background, Mode::Chain),
        (OnClose::Quit, Mode::Bypass),
    ] {
        let bench = Bench::started();
        let block = bench.block();
        let config = Config {
            on_close,
            ..Config::default()
        };
        let core = Core::new(bench.effect, config, None);
        let mut window = Local::new(Hub::new(core, None, Lifetime::Stays));
        window.send(Request::Watch(true));
        window.send(Request::SetBypass(true));
        let told = || block.read_control().unwrap().1;
        assert!(told().original);
        let last = block.sequence();
        window.close();
        assert_eq!((told().mode, told().original), (mode, false));
        assert_eq!(block.sequence(), last + 1, "{on_close:?}");
    }
}

#[test]
fn the_last_word_is_tried_again_if_others_keep_it_out() {
    let mut bench = Bench::started();
    let last = bench.effect.control(Mode::Bypass);
    let mut tries = 0;
    let held = bench.effect.held.as_mut().unwrap();
    held.write_last(|block| {
        tries += 1;
        tries == 5 && block.write_control(&last)
    });
    assert_eq!((bench.told(), tries), (last, 5));
    // They may never stop, and the program has to end.
    let held = bench.effect.held.as_mut().unwrap();
    assert!(!held.write_last(|_| false));
    assert_eq!(bench.effect.in_the_way(), "others kept writing to it");
}

#[test]
fn the_last_word_goes_by_who_is_in_front_of_the_machine_now() {
    let mut bench = Bench::started();
    // Somebody else has come since the last look.
    bench.world().seen().session_active = false;
    bench.effect.leave(Leaving::Asked);
    assert_eq!(bench.told().mode, Mode::Chain);
}

/// The moment at which something changes for somebody who waits since the
/// beginning.
fn after(world: &World, seconds: u64) -> bool {
    world.now >= Duration::from_secs(1_000 + seconds)
}

#[test]
fn quitting_while_the_block_does_not_open_waits_until_it_does() {
    // The world as it is at first, and how it comes round while the last word
    // is waited with.
    type Case = (&'static str, fn(&mut World), fn(&mut World));
    let cases: [Case; 5] = [
        (
            "it is still being opened",
            |world| world.block = None,
            |world| {
                if after(world, 11) {
                    world.block = Some(Ok(world.shared));
                }
            },
        ),
        (
            "opening it has failed",
            |world| world.block = Some(Err(ErrorKind::PermissionDenied)),
            |world| {
                if after(world, 3) {
                    world.block = Some(Ok(world.shared));
                }
            },
        ),
        (
            "it fails only while it is waited for",
            |world| world.block = None,
            |world| {
                world.block = Some(if after(world, 6) {
                    Ok(world.shared)
                } else {
                    Err(ErrorKind::PermissionDenied)
                });
            },
        ),
        (
            "nothing of the machine is known yet",
            |world| world.seen = None,
            |world| {
                if after(world, 1) {
                    world.seen = Some(healthy());
                }
            },
        ),
        ("it is there with the first look", |_| {}, |_| {}),
    ];
    for (name, at_first, meanwhile) in cases {
        let mut bench = Bench::new();
        at_first(&mut bench.world());
        bench.effect.start(None, &settings(3.0));
        bench.effect.listen(true);
        bench.world().meanwhile = Some(meanwhile);
        bench.effect.leave(Leaving::Asked);
        let shared = bench.world().shared;
        let told = shared.read_control().unwrap().1;
        assert_eq!(told.mode, Mode::Bypass, "{name}");
        assert_eq!(told.settings, settings(3.0), "{name}");
        assert!(!bench.world().is_open(), "{name}");
        assert_eq!(bench.last_recording(), None, "{name}");
        assert_eq!(LOGGED.take(), [""; 0], "{name}");
        // That was the last word.
        let sequence = shared.sequence();
        bench.pass(20, |_| {});
        assert_eq!(shared.sequence(), sequence, "{name}");
    }
}

#[test]
fn a_block_that_is_spoilt_at_the_end_is_opened_anew_and_told() {
    let mut bench = Bench::new();
    let words = Box::leak(zeroed());
    let mended = bench.world().shared;
    let ours = bench.effect.control(Mode::Chain);
    bench.world().block = Some(Ok(Block::format(words, &ours)));
    bench.effect.start(None, &settings(3.0));
    words[0].store(0, Ordering::Relaxed);
    // Mended by whoever opens it, which takes a moment.
    let mut world = bench.world();
    world.block = None;
    world.now += AGAIN;
    world.meanwhile = Some(|world| world.block = Some(Ok(world.shared)));
    drop(world);
    bench.effect.leave(Leaving::Asked);
    assert_eq!(mended.read_control().unwrap().1.mode, Mode::Bypass);
}

#[test]
fn quitting_comes_to_an_end_if_the_block_never_opens() {
    let refused = std::io::Error::from(ErrorKind::PermissionDenied).to_string();
    for (there, reason) in [
        (None, "it did not open"),
        (Some(Err(ErrorKind::PermissionDenied)), refused.as_str()),
    ] {
        let mut bench = Bench::new();
        let shared = bench.world().shared;
        let sequence = shared.sequence();
        bench.world().block = there;
        bench.effect.start(None, &settings(3.0));
        bench.effect.listen(true);
        let recordings = bench.world().recorded.len();
        let begun = bench.world().now;
        // Windows does not show the microphone in use while it is waited for.
        bench.world().meanwhile = Some(|world| assert_eq!(world.recorded.last(), Some(&None)));
        bench.effect.leave(Leaving::Asked);
        let waited = bench.world().now - begun;
        // As the README has it: the window stands still for that long.
        assert_eq!(waited.as_secs(), 15, "{waited:?}");
        // Nothing else tells the user that the voice stays processed.
        let logged = LOGGED.take();
        assert_eq!(logged.len(), 1);
        for words in ["still get the processed voice", "15 seconds", reason] {
            assert!(logged[0].contains(words), "{logged:?}");
        }
        assert_eq!(bench.last_recording(), None);
        assert_eq!(
            bench.world().recorded.len(),
            recordings + 1,
            "it ends at once"
        );
        // Nor is it taken, or anything written, once it could be opened.
        bench.world().block = Some(Ok(shared));
        let asked = bench.world().mapped.len();
        bench.pass(20, |_| {});
        assert_eq!(bench.world().mapped.len(), asked);
        assert!(!bench.world().is_open());
        assert_eq!(shared.sequence(), sequence);
    }
}

fn of_another_block() -> Installation {
    Installation::Whole(Whole {
        block: Some(VERSION + 1),
        ..whole()
    })
}

#[test]
fn nothing_is_waited_for_at_the_end_that_is_not_ours_to_tell() {
    // And whether an effect may be there that goes on, which the log says.
    let not_ours: [(Change, bool); 9] = [
        (|seen| seen.claimed = false, false),
        (|seen| seen.session_active = false, false),
        (|seen| seen.installation = Installation::Nothing, false),
        (|seen| seen.installation = Installation::Changing, true),
        (|seen| seen.installation = LEFT_BEHIND, true),
        (
            |seen| seen.installation = Installation::Unreadable(Unread::Damaged),
            true,
        ),
        (|seen| seen.installation = of_another_block(), true),
        (
            |seen| {
                seen.installation = Installation::Unreadable(Unread::Damaged);
                seen.claimed = false;
            },
            false,
        ),
        (
            |seen| {
                seen.installation = Installation::Unreadable(Unread::Damaged);
                seen.session_active = false;
            },
            false,
        ),
    ];
    for (change, goes_on) in not_ours {
        let mut bench = Bench::new();
        bench.world().block = None;
        change(bench.world().seen());
        bench.effect.start(None, &settings(3.0));
        let begun = bench.world().now;
        bench.effect.leave(Leaving::Asked);
        assert_eq!(bench.world().now, begun);
        let logged = LOGGED.take();
        assert_eq!(logged.len(), usize::from(goes_on), "{logged:?}");
    }
    // Without a block the effect leaves the voice alone.
    let mut bench = Bench::new();
    bench.world().block = Some(Err(ErrorKind::NotFound));
    bench.effect.start(None, &settings(3.0));
    let begun = bench.world().now;
    bench.effect.leave(Leaving::Asked);
    assert_eq!(bench.world().now, begun);
    // And the end of the session waits for nothing at all. What was set last
    // may not have reached the block then, which the log says.
    type Case = (fn(&mut World), bool);
    let cases: [Case; 4] = [
        (|_| {}, false),
        (|world| world.block = None, true),
        (|world| world.block = Some(Err(ErrorKind::NotFound)), false),
        (|world| world.seen().claimed = false, false),
    ];
    for (change, told) in cases {
        for original in [false, true] {
            let mut bench = Bench::new();
            change(&mut bench.world());
            bench.effect.start(None, &settings(3.0));
            bench.effect.set_bypass(original);
            let begun = bench.world().now;
            bench.effect.leave(Leaving::SessionEnds);
            assert_eq!(bench.world().now, begun);
            let logged = LOGGED.take();
            assert_eq!(logged.len(), usize::from(told), "{logged:?}");
        }
    }
}

#[test]
fn the_microphones_are_those_that_can_be_used_and_the_processed_one_is_named() {
    let mut bench = Bench::started();
    let device = |id: &str, name: &str| InputDevice {
        id: id.to_owned(),
        name: name.to_owned(),
    };
    let second = endpoint(2, Presence::Active);
    assert_eq!(
        bench.effect.inputs(),
        Some(vec![
            device(ENDPOINT, "Microphone 1"),
            device(&second.id, "Microphone 2")
        ])
    );
    assert_eq!(bench.effect.default_input().as_deref(), Some(ENDPOINT));
    assert_eq!(bench.effect.delivery(), Delivery::Direct);
    assert_eq!(
        bench.effect.processed(),
        Some(device(ENDPOINT, "Microphone 1"))
    );
    assert_eq!(bench.effect.reach(), Reach::Every);
    bench.when(|seen| {
        if let Installation::Whole(whole) = &mut seen.installation {
            whole.reaches = None;
        }
    });
    assert_eq!(bench.effect.reach(), Reach::NotEvery);
    // Not there any more: by the name the setup noted.
    let gone = bench.when(|seen| seen.endpoints = Ok(Vec::new()));
    assert_eq!(gone, failed(ProcessorTrouble::MicrophoneGone));
    assert_eq!(bench.effect.processed(), Some(device(ENDPOINT, "Scarlett")));
    bench.when(|seen| seen.endpoints = Err("no service".to_owned()));
    assert_eq!(bench.effect.inputs(), None);
    assert_eq!(bench.effect.processed(), Some(device(ENDPOINT, "Scarlett")));
    // Who repairs it wants to know which one that is.
    bench.when(|seen| seen.installation = LEFT_BEHIND);
    assert_eq!(bench.effect.processed(), Some(device(ENDPOINT, "Scarlett")));
    for nothing in [
        Installation::Nothing,
        Installation::Changing,
        Installation::Unreadable(Unread::Foreign),
    ] {
        bench.when(|seen| seen.installation = nothing);
        assert_eq!(bench.effect.processed(), None);
    }
}

#[test]
fn the_name_of_a_microphone_does_not_disturb_the_sentence_it_stands_in() {
    let mut bench = Bench::started();
    let long = format!("Mic\r\n\u{202e}(\u{7}Größe)\u{61c}{}", "x".repeat(10_000));
    bench.when(|seen| seen.endpoints.as_mut().unwrap()[0].name = long);
    let listed = bench.effect.inputs().unwrap().remove(0).name;
    let processed = bench.effect.processed().unwrap().name;
    for name in [listed, processed] {
        assert!(name.starts_with("Mic   ( Größe) xxx"), "{name}");
        assert_eq!(name.chars().count(), 200);
    }
    // Every character that breaks a line or turns the text around.
    for disturbs in [
        '\u{61c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202e}', '\u{2028}', '\u{2029}',
        '\u{2066}', '\u{2069}',
    ] {
        bench.when(|seen| seen.endpoints.as_mut().unwrap()[0].name = format!("a{disturbs}b"));
        let name = bench.effect.inputs().unwrap().remove(0).name;
        assert_eq!(name, "a b", "{disturbs:?}");
    }
}

#[test]
fn nothing_that_can_stand_in_the_block_gets_out_as_nonsense() {
    let words = Box::leak(zeroed());
    let mut bench = Bench::new();
    let ours = bench.effect.control(Mode::Chain);
    bench.world().block = Some(Ok(Block::format(words, &ours)));
    bench.effect.start(None, &settings(3.0));
    let mut seed = 0x00C0_FFEE_u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut frames = Vec::new();
    for _ in 0..500 {
        // All but the head, without which the block would be let go of.
        for word in &words[3..] {
            let value = match random() % 4 {
                0 => u32::MAX,
                1 => f32::NAN.to_bits(),
                2 => f32::NEG_INFINITY.to_bits(),
                _ => random(),
            };
            word.store(value, Ordering::Relaxed);
        }
        bench.pass(10, |_| {});
        assert_eq!(bench.told().settings, settings(3.0));
        assert!(supports(bench.effect.rate() as f32));
        let meters = bench.effect.meters().unwrap();
        for value in [
            meters.input_peak_db,
            meters.input_rms_db,
            meters.output_peak_db,
            meters.output_rms_db,
            meters.gate_db,
            meters.compressor_db,
            meters.deesser_db,
            meters.limiter_db,
            meters.leveller_db,
        ] {
            assert!(value.is_finite());
        }
        assert!((0.0..=1.0).contains(&meters.voice));
        frames.clear();
        bench.effect.read_frames(&mut frames);
        assert!(frames.len() < 128);
        assert!(
            frames
                .iter()
                .all(|it| it.power.is_finite() && it.peak >= 0.0)
        );
    }
}

/// A frame of a quiet room, or of somebody who speaks.
fn frame(number: usize, speaks: bool) -> Frame {
    let level = match (speaks, number % 10) {
        (true, 0..8) => 0.05,
        _ => 0.0005 + 0.0001 * (number % 3) as f32,
    };
    Frame {
        power: level * level,
        peak: 4.0 * level,
    }
}

#[test]
fn a_calibration_is_measured_by_the_effect_while_somebody_is_in_a_call() {
    let bench = Bench::started();
    let mut core = Core::new(bench.effect, Config::default(), None);
    let world = bench.world;
    let block = world.0.borrow().block.unwrap().unwrap();
    // From before, and nothing the calibration is to know.
    let mut instance = Instance::join(block, stream(1));
    instance.begin(960);
    instance.measured(&Frame {
        power: 1.0,
        peak: 1.0,
    });
    core.start_calibration();
    let recorded = world.0.borrow().recorded.clone();
    assert!(matches!(&recorded[..], [Some(_)]), "it records by itself");

    let mut fed: [Vec<Frame>; 2] = Default::default();
    let mut result = None;
    for number in 0..1_000 {
        // The phase that was reported last says what is recorded now.
        let speaks = fed[0].len() >= 150;
        let frame = frame(number, speaks);
        fed[usize::from(speaks)].push(frame);
        instance.begin(960);
        instance.measured(&frame);
        instance.finish(960, State::Chain);
        let mut now = world.0.borrow().now;
        now += Duration::from_millis(20);
        world.0.borrow_mut().now = now;
        core.tick(now.as_secs_f64());
        while let Some(report) = core.next_report() {
            if let Report::Calibration {
                phase: Phase::Finished(finished),
                ..
            } = report
            {
                result = Some(finished);
            }
        }
        if result.is_some() {
            break;
        }
    }
    let found = result.expect("it ends").unwrap();
    assert_eq!((fed[0].len(), fed[1].len()), (150, 400));
    let expected = judge(&fed[0], &fed[1]).unwrap();
    assert!((found.speech_level_db - expected.speech_level_db).abs() < 0.1);
    assert!((found.noise_floor_db - expected.noise_floor_db).abs() < 0.1);
    assert_eq!(world.0.borrow().recorded.last(), Some(&None), "and stops");
}
