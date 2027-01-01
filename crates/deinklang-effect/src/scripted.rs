//! A machine that does what a test tells it to.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use deinklang_apo_setup::endpoint::{Endpoint, FxState, Presence};
use deinklang_apo_setup::names::DISABLE_EFFECTS;
use deinklang_apo_setup::plan::Slot;
use deinklang_apo_setup::registry::Value;
use deinklang_apo_setup::replace::build_name;
use deinklang_apo_setup::selftest::{Reached, Reaches};
use deinklang_dsp::Settings;
use deinklang_engine::InputDevice;
use deinklang_service::client::Notify;
use deinklang_windows::block::VERSION;
use deinklang_windows::identity::{CLSID, guid_string};
use deinklang_windows::instance::Stream;
use deinklang_windows::{Block, Control, Mode};

use crate::installation::{Installation, Whole};
use crate::recording::{Hearing, Recording};
use crate::senses::{Mapped, Seen, Senses, Silence};

/// The microphone with the effect.
pub const ENDPOINT: &str = "{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}";

/// The build of the effect the program came with.
pub const BUILD: u64 = 0xAB;

/// The registry value of the endpoint slot, where the effect is.
pub const OURS: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";

pub fn endpoint(number: u32, presence: Presence) -> Endpoint {
    Endpoint {
        id: ENDPOINT.replace("0001-", &format!("000{number}-")),
        name: format!("Microphone {number}"),
        presence,
    }
}

pub fn whole() -> Whole {
    Whole {
        endpoint: ENDPOINT.to_owned(),
        name: "Scarlett".to_owned(),
        slot: Some(Slot::Endpoint),
        build: Some(build_name(BUILD)),
        block: Some(VERSION),
        reaches: Some(Reaches {
            default: Reached::Ran,
            communications: Reached::Ran,
            raw: Reached::Ran,
            communications_raw: Reached::Ran,
        }),
        newer: false,
    }
}

/// The value with which effects are switched off.
pub fn switched_off() -> (String, Value) {
    (DISABLE_EFFECTS.to_owned(), Value::dword(1))
}

/// The effects of a microphone: which value names the effect or another one,
/// and whether they are switched off.
pub fn slots(values: &[(&str, bool)], off: bool) -> FxState {
    let class = |ours| if ours { CLSID } else { 1 };
    let mut values: Vec<_> = values
        .iter()
        .map(|&(name, ours)| (name.to_owned(), Value::string(&guid_string(class(ours)))))
        .collect();
    if off {
        values.push(switched_off());
    }
    FxState {
        exists: true,
        values,
    }
}

/// Everything is in place, and nobody records.
pub fn healthy() -> Seen {
    Seen {
        claimed: true,
        session_active: true,
        installation: Installation::Whole(whole()),
        recorded: Some(InputDevice {
            id: ENDPOINT.to_owned(),
            name: whole().name,
        }),
        changes: 1,
        at_work: None,
        silence: Silence::No,
        endpoints: Ok(vec![
            endpoint(1, Presence::Active),
            endpoint(2, Presence::Active),
            endpoint(3, Presence::Unplugged),
        ]),
        default_input: Some(ENDPOINT.to_owned()),
        effects: Some(slots(&[(OURS, true)], false)),
        others_recording: Some(false),
        recording: Hearing::Closed,
    }
}

/// A block as the setup leaves it.
pub fn block() -> Block<'static> {
    Block::in_memory(&Control {
        mode: Mode::Probe,
        original: false,
        settings: Settings::default(),
    })
}

pub fn stream(process: u32) -> Stream {
    Stream {
        process,
        rate: 48_000,
        channels: 1,
        max_frames: 480,
    }
}

/// The block while somebody has it open, which the test can see.
pub struct Open {
    block: Block<'static>,
    _open: Rc<()>,
}

impl Mapped for Open {
    fn block(&self) -> Block<'_> {
        self.block
    }
}

pub struct World {
    pub now: Duration,
    pub seen: Option<Seen>,
    /// The one that is there from the beginning, whatever becomes of it.
    pub shared: Block<'static>,
    /// None while it takes its time to open.
    pub block: Option<Result<Block<'static>, io::ErrorKind>>,
    open: Rc<()>,
    /// The installations a block was asked for of, and what a damaged one was
    /// to hold.
    pub mapped: Vec<(u32, Control)>,
    /// Everything that was wanted of the recording.
    pub recorded: Vec<Option<Recording>>,
    pub samples: Vec<f32>,
    /// What it was given to say that sound has begun.
    pub wake: Option<Notify>,
    /// What happens while somebody waits, each time.
    pub meanwhile: Option<fn(&mut World)>,
}

impl World {
    /// Whether anybody has the block open.
    pub fn is_open(&self) -> bool {
        Rc::strong_count(&self.open) > 1
    }

    pub fn seen(&mut self) -> &mut Seen {
        self.seen.as_mut().expect("something was seen")
    }
}

/// Copies share one world: the test keeps one.
#[derive(Clone)]
pub struct Scripted(pub Rc<RefCell<World>>);

impl Scripted {
    pub fn new() -> Self {
        let shared = block();
        Self(Rc::new(RefCell::new(World {
            now: Duration::from_secs(1_000),
            seen: Some(healthy()),
            shared,
            block: Some(Ok(shared)),
            open: Rc::new(()),
            mapped: Vec::new(),
            recorded: Vec::new(),
            samples: Vec::new(),
            wake: None,
            meanwhile: None,
        })))
    }
}

impl Senses for Scripted {
    type Mapped = Open;

    fn seen(&mut self) -> Option<Arc<Seen>> {
        self.0.borrow().seen.clone().map(Arc::new)
    }

    fn record(&mut self, wanted: Option<&Recording>) {
        self.0.borrow_mut().recorded.push(wanted.cloned());
    }

    fn take_samples(&mut self, into: &mut Vec<f32>) {
        into.append(&mut self.0.borrow_mut().samples);
    }

    fn wake_with(&mut self, wake: Notify) {
        self.0.borrow_mut().wake = Some(wake);
    }

    fn map_block(&mut self, installation: u32, control: &Control) -> Poll<io::Result<Open>> {
        let world = &mut *self.0.borrow_mut();
        world.mapped.push((installation, *control));
        match world.block {
            None => Poll::Pending,
            Some(Err(kind)) => Poll::Ready(Err(kind.into())),
            Some(Ok(block)) => Poll::Ready(Ok(Open {
                block,
                _open: world.open.clone(),
            })),
        }
    }

    fn now(&self) -> Duration {
        self.0.borrow().now
    }

    fn wait(&mut self, time: Duration) {
        let world = &mut *self.0.borrow_mut();
        world.now += time;
        if let Some(meanwhile) = world.meanwhile {
            meanwhile(world);
        }
    }
}
