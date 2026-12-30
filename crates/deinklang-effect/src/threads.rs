//! [`Senses`] on threads, over whatever answers the questions: one looks at
//! the machine, one records, and one opens the shared block when it is asked
//! for. None of them is the caller's, which draws a window and has lent its
//! thread to a part of Windows that these cannot work with (`crate::win`).

use std::io;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::task::Poll;
use std::thread;
use std::time::{Duration, Instant};

use deinklang_apo_setup::place::Place;
use deinklang_service::client::Notify;
use deinklang_windows::Control;

use crate::looking::{self, Looker, Machine};
use crate::recorder::{Heard, Microphones, Recorder, locked};
use crate::recording::Recording;
use crate::senses::{Mapped, Seen, Senses};

/// Everything that differs between Windows and a test.
pub trait Platform: Send + Sync + 'static {
    type Machine: Machine;
    type Microphones: Microphones;
    type Mapped: Mapped + Send + 'static;

    /// Called on the thread that looks, and used there only.
    fn machine(&self) -> Self::Machine;

    /// Called on the thread that records, and used there only.
    fn microphones(&self) -> Self::Microphones;

    /// Opens the shared block, made anew with `control` if it is damaged.
    /// Called on a thread of its own each time.
    fn map(&self, control: &Control) -> io::Result<Self::Mapped>;
}

/// What the threads and the caller share.
struct Shared {
    seen: Mutex<Option<Arc<Seen>>>,
    heard: Mutex<Heard>,
    /// Something else is wanted of the recording, or it is over.
    wanted: Condvar,
    /// Called when the recording begins to sound different.
    wake: Mutex<Option<Notify>>,
    over: Mutex<bool>,
    ended: Condvar,
}

/// The opening of the block for one installation.
struct Opening<M> {
    installation: u32,
    result: Receiver<io::Result<M>>,
}

/// `C` is the claim to be the one that looks after the effect, which is held
/// for as long as this is.
pub struct Threads<P: Platform, C> {
    platform: Arc<P>,
    shared: Arc<Shared>,
    opening: Option<Opening<P::Mapped>>,
    began: Instant,
    _claim: Option<C>,
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    // Not waited for at the end: a question to Windows can take longer than
    // the user wants to wait for the program to go.
    thread::Builder::new().name(name.into()).spawn(work)?;
    Ok(())
}

impl<P: Platform, C> Threads<P, C> {
    /// `place` is where the setup keeps its files, if that is known.
    /// Without a claim nothing is written, whatever is seen.
    pub fn start(platform: P, place: Option<Place>, claim: Option<C>) -> io::Result<Self> {
        let platform = Arc::new(platform);
        let shared = Arc::new(Shared {
            seen: Mutex::new(None),
            heard: Mutex::default(),
            wanted: Condvar::new(),
            wake: Mutex::new(None),
            over: Mutex::new(false),
            ended: Condvar::new(),
        });
        let began = Instant::now();
        let this = Self {
            platform: platform.clone(),
            shared: shared.clone(),
            opening: None,
            began,
            _claim: claim,
        };
        let claimed = this._claim.is_some();
        let (for_looking, seen) = (platform.clone(), shared.clone());
        let looking = move || look(&*for_looking, place, claimed, began, &seen);
        spawn("machine", looking)?;
        spawn("recording", move || record(&*platform, began, &shared))?;
        Ok(this)
    }
}

fn look<P: Platform>(
    platform: &P,
    place: Option<Place>,
    claimed: bool,
    began: Instant,
    shared: &Shared,
) {
    let machine = platform.machine();
    let mut looker = Looker::new(machine, place, claimed, std::process::id());
    loop {
        let seen = Arc::new(looker.look(began.elapsed()));
        *locked(&shared.seen) = Some(seen);
        let over = locked(&shared.over);
        let waited = shared
            .ended
            .wait_timeout_while(over, looking::EVERY, |over| !*over);
        if waited.map_or(true, |(over, _)| *over) {
            return;
        }
    }
}

fn record<P: Platform>(platform: &P, began: Instant, shared: &Shared) {
    let mut recorder = Recorder::new(platform.microphones());
    loop {
        let pause = recorder.turn(&shared.heard, || began.elapsed());
        if recorder.noticed() {
            // Called with nothing locked: whoever is woken comes for more.
            let wake = locked(&shared.wake).clone();
            if let Some(wake) = wake {
                wake();
            }
        }
        let heard = locked(&shared.heard);
        let nothing_new =
            |heard: &mut Heard| heard.number() == recorder.number() && !is_over(shared);
        // A lock that a crash left behind ends this thread like the rest.
        let waited = match pause {
            Some(pause) => shared
                .wanted
                .wait_timeout_while(heard, pause, nothing_new)
                .is_ok(),
            None => shared.wanted.wait_while(heard, nothing_new).is_ok(),
        };
        if !waited || is_over(shared) {
            return;
        }
    }
}

fn is_over(shared: &Shared) -> bool {
    *locked(&shared.over)
}

impl<P: Platform, C> Senses for Threads<P, C> {
    type Mapped = P::Mapped;

    fn seen(&mut self) -> Option<Arc<Seen>> {
        let mut newest = locked(&self.shared.seen).clone()?;
        let hearing = locked(&self.shared.heard).hearing().clone();
        // What was opened for an installation that has changed is not kept:
        // the setup may be about to remove the file.
        self.opening
            .take_if(|opening| opening.installation != newest.changes);
        if newest.recording != hearing {
            Arc::make_mut(&mut newest).recording = hearing;
        }
        Some(newest)
    }

    fn record(&mut self, wanted: Option<&Recording>) {
        locked(&self.shared.heard).want(wanted);
        self.shared.wanted.notify_all();
    }

    fn take_samples(&mut self, into: &mut Vec<f32>) {
        locked(&self.shared.heard).take(into);
    }

    fn wake_with(&mut self, wake: Notify) {
        *locked(&self.shared.wake) = Some(wake);
    }

    fn map_block(&mut self, installation: u32, control: &Control) -> Poll<io::Result<P::Mapped>> {
        let begun = self.opening.take();
        let opening = match begun.filter(|opening| opening.installation == installation) {
            Some(opening) => opening,
            None => {
                let (send, result) = channel();
                let (platform, control) = (self.platform.clone(), *control);
                // If nobody waits for it any more it is closed again.
                let open = move || drop(send.send(platform.map(&control)));
                spawn("shared block", open)?;
                Opening {
                    installation,
                    result,
                }
            }
        };
        match opening.result.try_recv() {
            Ok(result) => Poll::Ready(result),
            Err(TryRecvError::Disconnected) => Poll::Ready(Err(io::Error::other(
                "the thread that opens it has crashed",
            ))),
            Err(TryRecvError::Empty) => {
                self.opening = Some(opening);
                Poll::Pending
            }
        }
    }

    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    fn wait(&mut self, time: Duration) {
        thread::sleep(time);
    }
}

impl<P: Platform, C> Drop for Threads<P, C> {
    fn drop(&mut self) {
        *locked(&self.shared.over) = true;
        // Taken once, so that a thread between its look and its waiting is not
        // passed over.
        drop(locked(&self.shared.heard));
        self.shared.ended.notify_all();
        self.shared.wanted.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread::ThreadId;

    use deinklang_apo_setup::endpoint::{Endpoint, FxState};
    use deinklang_apo_setup::selftest::StreamMode;
    use deinklang_dsp::Settings;
    use deinklang_service::audio::{Audio, Leaving};
    use deinklang_service::proto::AudioState;
    use deinklang_windows::{Block, Mode};

    use super::*;
    use crate::effect::Effect;
    use crate::installation::Installation;
    use crate::installation::tests::Directory;
    use crate::looking::Session;
    use crate::recorder::{Format, Packet, Stream};
    use crate::recording::{Hearing, Refusal};
    use crate::scripted::{BUILD, ENDPOINT, OURS, block, endpoint, slots};

    /// How long anything may take before a test gives up.
    const PATIENCE: Duration = Duration::from_secs(60);

    #[track_caller]
    fn eventually<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
        let give_up = Instant::now() + PATIENCE;
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < give_up, "gave up waiting for {what}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// A machine that answers from its threads.
    #[derive(Default)]
    struct World {
        /// Which thread did what.
        looked: Mutex<Vec<ThreadId>>,
        recorded: Mutex<Vec<ThreadId>>,
        mapped: Mutex<Vec<ThreadId>>,
        /// Held by a test to keep the block from opening.
        in_the_way: Mutex<()>,
        /// What opening comes to; a crash if there is nothing.
        block: Mutex<Option<Result<Block<'static>, io::ErrorKind>>>,
        /// How many hold the block, and how many streams there are.
        held: AtomicUsize,
        streams: AtomicUsize,
    }

    #[derive(Clone, Default)]
    struct Scripted(Arc<World>);

    impl Scripted {
        fn with(block: Block<'static>) -> Self {
            let this = Self::default();
            *locked(&this.0.block) = Some(Ok(block));
            this
        }
    }

    struct Held(Arc<World>, Block<'static>);

    impl Mapped for Held {
        fn block(&self) -> Block<'_> {
            self.1
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.held.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct Tone(Arc<World>);

    impl Drop for Tone {
        fn drop(&mut self) {
            self.0.streams.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl Stream for Tone {
        fn format(&self) -> Format {
            Format {
                tag: 3,
                identifier: None,
                bits: 32,
                channels: 1,
                frame: 4,
                rate: 16_000,
            }
        }

        fn next(&mut self, take: &mut dyn FnMut(Packet<'_>)) -> Result<bool, Refusal> {
            take(Packet::Audio(&0.5_f32.to_le_bytes()));
            Ok(false)
        }
    }

    impl Microphones for Scripted {
        type Stream = Tone;

        fn open(&mut self, wanted: &Recording) -> Result<Tone, Refusal> {
            locked(&self.0.recorded).push(thread::current().id());
            assert_eq!(wanted.endpoint, ENDPOINT);
            self.0.streams.fetch_add(1, Ordering::SeqCst);
            Ok(Tone(self.0.clone()))
        }
    }

    impl Machine for Scripted {
        fn default_input(&mut self) -> Option<String> {
            None
        }

        fn sound(&mut self) -> Option<bool> {
            Some(true)
        }

        fn session_active(&mut self) -> Option<bool> {
            Some(true)
        }

        fn endpoints(&mut self) -> Result<Vec<Endpoint>, String> {
            locked(&self.0.looked).push(thread::current().id());
            use deinklang_apo_setup::endpoint::Presence;
            Ok(vec![endpoint(1, Presence::Active)])
        }

        fn effects(&mut self, _: &str) -> Option<FxState> {
            Some(slots(&[(OURS, true)], false))
        }

        fn sessions(&mut self, _: &str) -> Option<Vec<Option<Session>>> {
            Some(Vec::new())
        }
    }

    impl Platform for Scripted {
        type Machine = Self;
        type Microphones = Self;
        type Mapped = Held;

        fn machine(&self) -> Self {
            self.clone()
        }

        fn microphones(&self) -> Self {
            self.clone()
        }

        fn map(&self, _: &Control) -> io::Result<Held> {
            locked(&self.0.mapped).push(thread::current().id());
            drop(locked(&self.0.in_the_way));
            let block = (*locked(&self.0.block)).expect("this crash is part of a test")?;
            self.0.held.fetch_add(1, Ordering::SeqCst);
            Ok(Held(self.0.clone(), block))
        }
    }

    type Side = Threads<Scripted, Arc<()>>;

    fn start(world: &Scripted, directory: &Directory, claim: Option<Arc<()>>) -> Side {
        Threads::start(world.clone(), Some(directory.place()), claim).unwrap()
    }

    fn control() -> Control {
        Control {
            mode: Mode::Chain,
            original: false,
            settings: Settings::default(),
        }
    }

    fn recording() -> Recording {
        Recording {
            installation: 1,
            endpoint: ENDPOINT.to_owned(),
            mode: StreamMode::Default,
        }
    }

    #[test]
    fn every_question_is_asked_on_a_thread_that_is_not_the_caller_s() {
        let directory = Directory::new();
        directory.install(Some("efx"));
        let world = Scripted::with(block());
        let mut side = start(&world, &directory, Some(Arc::new(())));
        let seen = eventually("a picture", || side.seen());
        assert!(matches!(seen.installation, Installation::Whole(_)) && seen.claimed);
        assert_eq!(seen.recording, Hearing::Closed);
        side.record(Some(&recording()));
        let rate = 16_000;
        eventually("the recording", || {
            (side.seen()?.recording == Hearing::Open { rate }).then_some(())
        });
        let mut samples = Vec::new();
        eventually("samples", || {
            side.take_samples(&mut samples);
            (samples.len() > 1).then_some(())
        });
        assert!(samples.iter().all(|sample| *sample == 0.5));
        let opened = eventually("the block", || {
            match side.map_block(seen.changes, &control()) {
                Poll::Ready(opened) => Some(opened),
                Poll::Pending => None,
            }
        });
        assert!(opened.is_ok());
        let me = thread::current().id();
        let threads = [
            locked(&world.0.looked)[0],
            locked(&world.0.recorded)[0],
            locked(&world.0.mapped)[0],
        ];
        assert!(!threads.contains(&me));
        assert_ne!(threads[0], threads[1], "a slow question makes no gap");
        // It ends the recording at once.
        side.record(None);
        eventually("the end of the recording", || {
            (world.0.streams.load(Ordering::SeqCst) == 0).then_some(())
        });
    }

    #[test]
    fn the_recording_wakes_whoever_looks_when_sound_begins() {
        let directory = Directory::new();
        let world = Scripted::with(block());
        let mut side = start(&world, &directory, None);
        let woken = Arc::new(AtomicUsize::new(0));
        let count = woken.clone();
        side.wake_with(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        side.record(Some(&recording()));
        eventually("the first sound", || {
            (woken.load(Ordering::SeqCst) == 1).then_some(())
        });
        // The tone goes on as it was, which is nothing to be woken for.
        let mut samples = Vec::new();
        eventually("more of it", || {
            side.take_samples(&mut samples);
            (samples.len() > 5).then_some(())
        });
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_block_that_takes_its_time_is_opened_once_and_handed_out_once() {
        let directory = Directory::new();
        let world = Scripted::with(block());
        let mut side = start(&world, &directory, None);
        let in_the_way = locked(&world.0.in_the_way);
        for _ in 0..50 {
            assert!(side.map_block(0, &control()).is_pending());
            thread::sleep(Duration::from_millis(1));
        }
        drop(in_the_way);
        let open = |side: &mut Side| {
            eventually("the block", || match side.map_block(0, &control()) {
                Poll::Ready(opened) => Some(opened),
                Poll::Pending => None,
            })
        };
        assert!(open(&mut side).is_ok());
        assert_eq!(locked(&world.0.mapped).len(), 1);
        // Asked again it begins anew, and says so if it fails or crashes.
        *locked(&world.0.block) = Some(Err(io::ErrorKind::PermissionDenied));
        let refused = open(&mut side).err().unwrap();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        *locked(&world.0.block) = None;
        let crashed = open(&mut side).err().unwrap();
        assert!(crashed.to_string().contains("crashed"));
        assert_eq!(locked(&world.0.mapped).len(), 3);
    }

    #[test]
    fn a_block_nobody_has_fetched_is_let_go_of_when_a_setup_begins() {
        let directory = Directory::new();
        let mut journal = directory.install(Some("efx"));
        let world = Scripted::with(block());
        let mut side = start(&world, &directory, None);
        let changes = eventually("a picture", || side.seen()).changes;
        assert!(side.map_block(changes, &control()).is_pending());
        eventually("the block", || {
            (world.0.held.load(Ordering::SeqCst) == 1).then_some(())
        });
        journal.backup.slot = None;
        journal.save().unwrap();
        eventually("the end of it", || {
            side.seen();
            (world.0.held.load(Ordering::SeqCst) == 0).then_some(())
        });
        // One for an installation that is gone is dropped when it opens.
        let in_the_way = locked(&world.0.in_the_way);
        assert!(side.map_block(8, &control()).is_pending());
        eventually("the thread", || {
            (locked(&world.0.mapped).len() == 2).then_some(())
        });
        assert!(side.map_block(9, &control()).is_pending());
        drop(in_the_way);
        eventually("the second", || {
            side.map_block(9, &control()).is_ready().then_some(())
        });
        assert_eq!(locked(&world.0.mapped).len(), 3, "it is not the one for 8");
        eventually("both to go", || {
            (world.0.held.load(Ordering::SeqCst) == 0).then_some(())
        });
    }

    #[test]
    fn the_claim_is_held_for_as_long_as_the_audio_side_is_there() {
        for records in [true, false] {
            let directory = Directory::new();
            let world = Scripted::with(block());
            let claim = Arc::new(());
            let mut side = start(&world, &directory, Some(claim.clone()));
            side.record(Some(&recording()));
            eventually("the recording", || {
                (world.0.streams.load(Ordering::SeqCst) == 1).then_some(())
            });
            if !records {
                side.record(None);
                eventually("the end of the recording", || {
                    (world.0.streams.load(Ordering::SeqCst) == 0).then_some(())
                });
                // By now its thread waits, and only being told wakes it.
                thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(Arc::strong_count(&claim), 2);
            drop(side);
            assert_eq!(Arc::strong_count(&claim), 1);
            // And the threads end, the one that looks as well: each has a copy.
            eventually("the threads to end", || {
                (Arc::strong_count(&world.0) == 1).then_some(())
            });
        }
    }

    #[test]
    fn quitting_right_after_the_start_gives_the_microphone_back() {
        let directory = Directory::new();
        directory.install(Some("efx"));
        let shared = block();
        let world = Scripted::with(shared);
        let side = start(&world, &directory, Some(Arc::new(())));
        let mut effect = Effect::new(side, Some(BUILD));
        effect.start(None, &Settings::default());
        // Nothing has had the time to open.
        assert_eq!(effect.state(), AudioState::Connecting);
        let began = Instant::now();
        effect.leave(Leaving::Asked);
        assert_eq!(shared.read_control().unwrap().1.mode, Mode::Bypass);
        assert!(began.elapsed() < Duration::from_secs(10));
        assert_eq!(world.0.held.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn whoever_waits_for_the_block_sleeps_meanwhile() {
        // Quitting waits like this for seconds, which would keep a processor
        // busy.
        let mut side = start(&Scripted::default(), &Directory::new(), None);
        let (began, time) = (Instant::now(), Duration::from_millis(30));
        side.wait(time);
        assert!(began.elapsed() >= time);
    }

    #[test]
    fn without_a_claim_nothing_is_written() {
        let directory = Directory::new();
        directory.install(Some("efx"));
        let shared = block();
        let sequence = shared.sequence();
        let world = Scripted::with(shared);
        let mut effect = Effect::new(start(&world, &directory, None), Some(BUILD));
        effect.start(None, &Settings::default());
        eventually("a picture", || {
            effect.poll();
            (effect.state() != AudioState::Connecting).then_some(())
        });
        effect.leave(Leaving::Asked);
        assert_eq!(shared.sequence(), sequence);
        assert!(locked(&world.0.mapped).is_empty());
    }
}
