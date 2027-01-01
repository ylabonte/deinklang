//! What Windows answers. Nothing is decided here: how often a question is
//! asked, on which thread, and what an answer means is all said in the modules
//! that every system compiles and tests ([`crate::threads`]).
//!
//! Every thread that uses the audio API makes COM usable for itself, for many
//! threads at once. On the window's own thread that is not possible: its
//! toolkit calls `OleInitialize` there, and the audio API is then refused
//! (`RPC_E_CHANGED_MODE`).

use std::io;

/// What sets a microphone up for a window.
pub use deinklang_apo_setup::Setup;
use deinklang_apo_setup::endpoint::{Endpoint, FxState};
use deinklang_apo_setup::journal::guid_of;
use deinklang_apo_setup::library::BUILD;
use deinklang_apo_setup::place::Place;
use deinklang_apo_setup::services::Sound;
use deinklang_apo_setup::win;
use deinklang_apo_setup::win::endpoints::{self, Com, enumerator, initialize_com};
use deinklang_apo_setup::win::registry::WindowsRegistry;
use deinklang_apo_setup::win::streams::{self, Opened, reason};
use deinklang_engine::InputDevice;
use deinklang_windows::identity::BLOCK_FILE;
use deinklang_windows::{Block, Control, mapping};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AudioSessionStateActive, IAudioSessionControl2,
    IAudioSessionManager2,
};
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::System::RemoteDesktop::{
    WTS_CONNECTSTATE_CLASS, WTS_CURRENT_SESSION, WTSActive, WTSConnectState, WTSFreeMemory,
    WTSQuerySessionInformationW,
};
use windows::core::{HSTRING, Interface, PWSTR};

use crate::effect::{Effect, usable};
use crate::looking::{Machine, Session};
use crate::recorder::{Format, Microphones, Packet, Stream};
use crate::recording::{Recording, Refusal};
use crate::senses::Mapped;
use crate::threads::{Platform, Threads};

/// The audio side of a program on Windows. `C` is the claim to be the one that
/// looks after the effect for its user; without one nothing is written.
pub type OnWindows<C> = Effect<Threads<Windows, C>>;

/// The audio side, looking at this machine. It fails if Windows has no thread
/// left for it.
pub fn effect<C>(claim: Option<C>) -> io::Result<OnWindows<C>> {
    let place = win::place().ok();
    let windows = Windows {
        place: place.clone(),
    };
    Ok(Effect::new(Threads::start(windows, place, claim)?, BUILD))
}

/// The microphones that can be used, for whoever asks once. Takes as long as
/// Windows does.
pub fn inputs() -> Result<Vec<InputDevice>, String> {
    let listed = std::thread::spawn(|| Asked::new().endpoints()).join();
    let listed = listed.unwrap_or_else(|_| Err("listing the microphones has crashed".to_owned()));
    listed.map(|endpoints| usable(&endpoints))
}

/// Where everything is on this machine.
pub struct Windows {
    /// Where the setup keeps its files, if Windows says where that is.
    place: Option<Place>,
}

impl Platform for Windows {
    type Machine = Asked;
    type Microphones = Recordings;
    type Mapped = mapping::Mapped;

    fn machine(&self) -> Asked {
        Asked::new()
    }

    fn microphones(&self) -> Recordings {
        // If this fails, so does every try to open one, and says why.
        Recordings(initialize_com())
    }

    fn map(&self, control: &Control) -> io::Result<mapping::Mapped> {
        let place = self.place.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let path = place.directory().join(BLOCK_FILE);
        // It is written to: not into a file that somebody else has put there, or
        // can put there from now on.
        if !place.holds(&path)? {
            return Err(io::ErrorKind::NotFound.into());
        }
        // One that is in order stays as it is.
        mapping::mend(&path, control)
    }
}

impl Mapped for mapping::Mapped {
    fn block(&self) -> Block<'_> {
        self.block()
    }
}

/// What answers the questions about the machine, on the thread it was made on.
pub struct Asked {
    com: windows::core::Result<Com>,
    registry: WindowsRegistry,
}

impl Asked {
    fn new() -> Self {
        Self {
            // As for the recordings.
            com: initialize_com(),
            registry: WindowsRegistry::machine(),
        }
    }
}

impl Machine for Asked {
    fn session_active(&mut self) -> Option<bool> {
        let mut answer = PWSTR::null();
        let mut length = 0;
        // SAFETY: both places are valid for the call. What is returned is the
        // number of a state, as long as `length` says, and is freed after it
        // was read.
        unsafe {
            WTSQuerySessionInformationW(
                None,
                WTS_CURRENT_SESSION,
                WTSConnectState,
                &mut answer,
                &mut length,
            )
            .ok()?;
            let state = answer.0.cast::<WTS_CONNECTSTATE_CLASS>();
            let known = length as usize >= size_of::<WTS_CONNECTSTATE_CLASS>();
            let active = known.then(|| state.read_unaligned() == WTSActive);
            WTSFreeMemory(state.cast());
            active
        }
    }

    fn endpoints(&mut self) -> Result<Vec<Endpoint>, String> {
        let com = self.com.clone().map_err(|error| error.to_string())?;
        endpoints::capture(com).map_err(|error| error.to_string())
    }

    fn default_input(&mut self) -> Option<String> {
        endpoints::default_capture(self.com.clone().ok()?)
    }

    fn sound(&mut self) -> Option<bool> {
        match win::sound().ok()? {
            Sound::Runs => Some(true),
            Sound::Stopped => Some(false),
            Sound::Changing => None,
        }
    }

    fn effects(&mut self, endpoint: &str) -> Option<FxState> {
        FxState::read(&self.registry, guid_of(endpoint)).ok()
    }

    fn sessions(&mut self, endpoint: &str) -> Option<Vec<Option<Session>>> {
        // SAFETY: plain COM calls on live interfaces.
        let list = || unsafe {
            let device = enumerator(self.com.clone()?)?.GetDevice(&HSTRING::from(endpoint))?;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            let one = |number| {
                let session: IAudioSessionControl2 = sessions.GetSession(number)?.cast()?;
                windows::core::Result::Ok(Session {
                    process: session.GetProcessId()?,
                    active: session.GetState()? == AudioSessionStateActive,
                })
            };
            let listed = (0..sessions.GetCount()?).map(|number| one(number).ok());
            windows::core::Result::Ok(listed.collect())
        };
        list().ok()
    }
}

fn refusal(error: &windows::core::Error) -> Refusal {
    Refusal::of(error.code().0 as u32, reason(error))
}

/// What opens recordings, on the thread it was made on.
pub struct Recordings(windows::core::Result<Com>);

impl Microphones for Recordings {
    type Stream = Running;

    fn open(&mut self, wanted: &Recording) -> Result<Running, Refusal> {
        let endpoint = HSTRING::from(&wanted.endpoint);
        let com = self.0.as_ref().map_err(refusal)?;
        let opened =
            streams::open(*com, &endpoint, wanted.mode).map_err(|error| refusal(&error))?;
        // SAFETY: a live interface that was initialised.
        unsafe { opened.client.Start() }.map_err(|error| refusal(&error))?;
        Ok(Running(opened))
    }
}

/// A recording, which ends when this is dropped.
pub struct Running(Opened);

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: a live interface. One that Windows has ended already cannot
        // be stopped, which is just as well.
        let _ = unsafe { self.0.client.Stop() };
    }
}

impl Stream for Running {
    fn format(&self) -> Format {
        let format = &self.0.format;
        Format {
            tag: format.tag,
            identifier: format.identifier,
            bits: format.bits,
            channels: format.channels,
            frame: format.frame,
            rate: format.rate,
        }
    }

    fn next(&mut self, take: &mut dyn FnMut(Packet<'_>)) -> Result<bool, Refusal> {
        let Opened {
            capture, format, ..
        } = &self.0;
        let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
        // SAFETY: the interface is live and the places are valid. The packet
        // is as many frames long as is said, of the size the format says, and
        // stays until it is given back.
        unsafe {
            if capture
                .GetNextPacketSize()
                .map_err(|error| refusal(&error))?
                == 0
            {
                return Ok(false);
            }
            capture
                .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                .map_err(|error| refusal(&error))?;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            if silent || data.is_null() {
                take(Packet::Silence(frames as usize));
            } else {
                let bytes = frames as usize * usize::from(format.frame);
                take(Packet::Audio(std::slice::from_raw_parts(data, bytes)));
            }
            capture
                .ReleaseBuffer(frames)
                .map_err(|error| refusal(&error))?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use deinklang_apo_setup::selftest::StreamMode;
    use deinklang_windows::Mode;
    use deinklang_windows::trust::Expected;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Ole::OleInitialize;

    use super::*;
    use crate::installation::Installation;
    use crate::recording::Hearing;
    use crate::senses::Senses;

    #[track_caller]
    fn eventually<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
        let give_up = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < give_up, "gave up waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A directory like the setup's, for one test.
    struct Directory(PathBuf);

    impl Directory {
        fn new(name: &str) -> Self {
            let name = format!("deinklang-win-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// The senses on it. No test looks at the real one, which can hold the
        /// installation of whoever runs it.
        fn senses(&self) -> Threads<Windows, ()> {
            // Its files belong to whoever runs the tests.
            let place = Some(Place::new(self.0.clone(), |path, _| Ok(path.exists())));
            let windows = Windows {
                place: place.clone(),
            };
            Threads::start(windows, place, Some(())).unwrap()
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The thread of a window, as its toolkit leaves it: the audio API cannot
    /// be used there.
    fn on_a_window_s_thread(test: impl FnOnce() + Send + 'static) {
        let window = std::thread::spawn(move || {
            // SAFETY: nothing is passed, and the thread ends with the test.
            unsafe { OleInitialize(None) }.unwrap();
            let refused = initialize_com().unwrap_err();
            assert_eq!(refused.code(), RPC_E_CHANGED_MODE);
            test();
        });
        window.join().unwrap();
    }

    #[test]
    fn a_window_s_thread_gets_to_know_the_machine() {
        on_a_window_s_thread(|| {
            let directory = Directory::new("machine");
            let mut senses = directory.senses();
            let seen = eventually("the first picture", || senses.seen());
            assert_eq!(seen.installation, Installation::Nothing);
            assert!(seen.claimed);
            // Whatever microphones there are, and there may be none: the same
            // as for a thread that has asked for itself.
            assert_eq!(seen.endpoints, Asked::on_its_own_thread());
            if let (Some(default), Ok(endpoints)) = (&seen.default_input, &seen.endpoints) {
                assert!(endpoints.iter().any(|endpoint| endpoint.id == *default));
            }
            if let Ok(endpoints) = &seen.endpoints {
                assert_eq!(inputs(), Ok(usable(endpoints)));
            }
        });
    }

    impl Asked {
        fn on_its_own_thread() -> Result<Vec<Endpoint>, String> {
            let asked = std::thread::spawn(|| {
                endpoints::capture(initialize_com().unwrap()).map_err(|error| error.to_string())
            });
            asked.join().unwrap()
        }
    }

    #[test]
    fn a_microphone_that_does_not_exist_is_refused_in_windows_words() {
        on_a_window_s_thread(|| {
            let directory = Directory::new("refused");
            let mut senses = directory.senses();
            senses.record(Some(&Recording {
                installation: 0,
                endpoint: "{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}".to_owned(),
                mode: StreamMode::Default,
            }));
            let refusal = eventually("the refusal", || match &senses.seen()?.recording {
                Hearing::Failed(refusal) => Some(refusal.clone()),
                _ => None,
            });
            assert!(matches!(refusal, Refusal::Other(words) if !words.is_empty()));
        });
    }

    #[test]
    fn the_block_is_opened_on_another_thread_and_made_good_if_it_is_damaged() {
        let directory = Directory::new("block");
        let file = directory.0.join(BLOCK_FILE);
        let control = Control {
            mode: Mode::Chain,
            original: false,
            settings: deinklang_dsp::Settings::default(),
        };
        let mut senses = directory.senses();
        let mut open = |installation| {
            eventually("the block", || {
                match senses.map_block(installation, &control) {
                    std::task::Poll::Ready(result) => Some(result),
                    std::task::Poll::Pending => None,
                }
            })
        };
        let missing = open(0).err().unwrap();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        std::fs::write(&file, vec![0; 64]).unwrap();
        let mapped = open(0).unwrap();
        let there = mapped.block().read_control().unwrap().1;
        assert_eq!(there, control.as_read());
        drop(mapped);
        // Nobody holds it any more: Windows lets it be removed and made anew.
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, "").unwrap();
    }

    #[test]
    fn a_block_in_a_directory_that_is_not_the_setup_s_is_not_opened() {
        let directory = Directory::new("foreign");
        std::fs::write(directory.0.join(BLOCK_FILE), vec![0; 64]).unwrap();
        // Whoever it belongs to, a file is no directory.
        let file = directory.0.join(BLOCK_FILE);
        let windows = Windows {
            place: Some(Place::new(file, mapping::verify)),
        };
        let control = Control {
            mode: Mode::Chain,
            original: false,
            settings: deinklang_dsp::Settings::default(),
        };
        let refused = windows.map(&control).err().unwrap();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        // Nor one that was not there when it was looked at.
        let windows = Windows {
            place: Some(Place::new(directory.0.clone(), |_, expected| {
                Ok(expected == Expected::Directory)
            })),
        };
        let missing = windows.map(&control).err().unwrap();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn session_and_registry_give_an_answer() {
        // One of a service is not active. That there is an answer is all that
        // can be said.
        assert!(Asked::new().session_active().is_some());
        let state = Asked::new().effects("{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}");
        assert!(state.is_some_and(|state| !state.exists));
    }
}
