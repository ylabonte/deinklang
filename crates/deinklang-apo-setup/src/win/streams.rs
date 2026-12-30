//! Opens a microphone the way programs do. The self-test watches whether the
//! processing object runs meanwhile, and the program's window listens.

use std::time::{Duration, Instant};

use deinklang_windows::mapping::Pulse;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Media::Audio::{
    AUDCLNT_E_RAW_MODE_UNSUPPORTED, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMOPTIONS_NONE,
    AUDCLNT_STREAMOPTIONS_RAW, AudioCategory_Communications, AudioCategory_Other,
    AudioClientProperties, DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient2, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows::core::HSTRING;

use super::endpoints::{Com, enumerator};
use crate::retry::within;
use crate::selftest::{
    ModeResult, NO_ANSWER, StreamFault, StreamMode, Verdict, delivers, in_words, not_opened,
    ran_enough, stream_fault, verdict, waited_enough,
};
use crate::text;

/// How long the object is watched before a stream is opened, to see
/// whether some other program keeps it busy.
const QUIET: Duration = Duration::from_millis(300);

/// How often to wait that long for the object to fall idle.
const SETTLE: u32 = 10;

/// How long the microphone gets to come back after the audio services
/// started.
const PATIENCE: Duration = Duration::from_secs(20);

/// The stream's buffer: 100 ms, in units of 100 ns.
const BUFFER: i64 = 1_000_000;

/// Waits until the audio service offers the endpoint as active; otherwise
/// returns the reason for the user.
pub fn wait_until_active(com: Com, endpoint: &HSTRING) -> Result<(), String> {
    let start = Instant::now();
    loop {
        // SAFETY: plain COM calls; the identifier is valid for the call.
        let active = unsafe {
            enumerator(com)
                .and_then(|enumerator| enumerator.GetDevice(endpoint))
                .and_then(|device| device.GetState())
        };
        match active {
            Ok(DEVICE_STATE_ACTIVE) => return Ok(()),
            Ok(_) if start.elapsed() > PATIENCE => {
                return Err("the microphone is not active (unplugged or disabled)".to_owned());
            }
            Err(error) if start.elapsed() > PATIENCE => return Err(reason(&error)),
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// How the samples of a stream lie: what of Windows' description of it
/// counts for somebody who reads them.
#[derive(Clone, Copy, Debug)]
pub struct MixFormat {
    pub tag: u16,
    /// What names the format if there is more to the description than fits
    /// into the short form of it.
    pub identifier: Option<u128>,
    pub bits: u16,
    pub channels: u16,
    /// The bytes of one moment, over all channels.
    pub frame: u16,
    pub rate: u32,
}

impl MixFormat {
    /// # Safety
    ///
    /// `format` has to point to a description that is as long as it says
    /// itself (`cbSize`), as the audio API hands them out.
    unsafe fn read(format: *const WAVEFORMATEX) -> Self {
        // SAFETY: by the contract above. The longer form is only read where
        // the shorter one says that it is there; neither is aligned.
        unsafe {
            let short = format.read_unaligned();
            let more = usize::from(short.cbSize);
            let long = more >= size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
            let long = long.then(|| format.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned());
            Self {
                tag: short.wFormatTag,
                identifier: long.map(|long| {
                    let identifier = long.SubFormat;
                    identifier.to_u128()
                }),
                bits: short.wBitsPerSample,
                channels: short.nChannels,
                frame: short.nBlockAlign,
                rate: short.nSamplesPerSec,
            }
        }
    }
}

/// A microphone that is open for recording in shared mode, and not started.
pub struct Opened {
    pub client: IAudioClient2,
    pub capture: IAudioCaptureClient,
    pub format: MixFormat,
}

/// Opens the endpoint for a stream of this kind.
pub fn open(com: Com, endpoint: &HSTRING, mode: StreamMode) -> windows::core::Result<Opened> {
    // SAFETY: plain COM calls on live interfaces, in the order the audio
    // API asks for; the mix format is freed as it asks.
    unsafe {
        let device = enumerator(com)?.GetDevice(endpoint)?;
        let client: IAudioClient2 = device.Activate(CLSCTX_ALL, None)?;
        // Category and options are what decides which effects Windows
        // puts on the stream, and have to be set before `Initialize`.
        client.SetClientProperties(&AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            bIsOffload: false.into(),
            eCategory: if mode.communications() {
                AudioCategory_Communications
            } else {
                AudioCategory_Other
            },
            Options: if mode.raw() {
                AUDCLNT_STREAMOPTIONS_RAW
            } else {
                AUDCLNT_STREAMOPTIONS_NONE
            },
        })?;
        let described = client.GetMixFormat()?;
        let format = MixFormat::read(described);
        let initialized =
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER, 0, described, None);
        CoTaskMemFree(Some(described.cast_const().cast()));
        initialized?;
        let capture = client.GetService()?;
        Ok(Opened {
            client,
            capture,
            format,
        })
    }
}

/// Records from the endpoint until `enough` says so, which is asked every
/// 20 ms with the time that passed and the number of packets that arrived,
/// and returns that number. `started` is called right before the stream
/// starts.
fn record(
    com: Com,
    endpoint: &HSTRING,
    mode: StreamMode,
    started: impl FnOnce(),
    enough: impl Fn(Duration, u32) -> bool,
) -> windows::core::Result<u32> {
    let Opened {
        client, capture, ..
    } = open(com, endpoint, mode)?;
    // SAFETY: plain COM calls on live interfaces, in the order the audio
    // API asks for.
    unsafe {
        started();
        client.Start()?;
        let start = Instant::now();
        let mut arrived = 0;
        while !enough(start.elapsed(), arrived) {
            std::thread::sleep(Duration::from_millis(20));
            // Takes what arrived, as a program would; the contents do not
            // matter.
            while capture.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0;
                let mut flags = 0;
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                capture.ReleaseBuffer(frames)?;
                arrived += 1;
            }
        }
        client.Stop()?;
        Ok(arrived)
    }
}

/// Whether the endpoint can be recorded from in this way: opens it as a
/// program does and waits until it delivers. Silence counts, as long as
/// it arrives. Right after the audio services started, [`wait_until_active`]
/// has to come first. One that does not come back is given up after
/// [`NO_ANSWER`]. That counts as unavailable, with which no installation
/// begins: its self-test would wait for the same effect.
pub fn deliver(com: Com, endpoint: &str, mode: StreamMode) -> Result<(), StreamFault> {
    let endpoint = HSTRING::from(endpoint);
    let recorded = within(NO_ANSWER, move || {
        record(com, &endpoint, mode, || {}, waited_enough)
    });
    match recorded {
        None => Err(StreamFault::Unavailable(text::no_answer())),
        Some(Ok(packets)) if delivers(packets) => Ok(()),
        Some(Ok(_)) => Err(StreamFault::Unavailable(
            "it opens, but hardly any audio arrives from it, or none".to_owned(),
        )),
        Some(Err(error)) => Err(stream_fault(error.code().0 as u32, reason(&error))),
    }
}

/// Records for a moment and returns how many blocks the object processed in
/// that time, and how many packets arrived.
fn watch(
    com: Com,
    endpoint: &HSTRING,
    mode: StreamMode,
    pulse: &Pulse,
) -> windows::core::Result<(u32, u32)> {
    let mut before = pulse.calls();
    let packets = record(com, endpoint, mode, || before = pulse.calls(), ran_enough)?;
    Ok((pulse.calls().wrapping_sub(before), packets))
}

/// An error of the audio API for the user, in English.
pub fn reason(error: &windows::core::Error) -> String {
    if error.code() == E_ACCESSDENIED {
        format!(
            "Windows denies access ({}); see Settings > Privacy & security > \
             Microphone > Let desktop apps access your microphone",
            error.message()
        )
    } else {
        let words = match error.message() {
            words if words.is_empty() => in_words(error.code().0 as u32).to_owned(),
            words => words,
        };
        format!("{words} ({:#010X})", error.code().0)
    }
}

/// Opens the endpoint in each of the four ways and judges each.
pub fn test(com: Com, endpoint: &str, pulse: &Pulse) -> Vec<ModeResult> {
    let endpoint = HSTRING::from(endpoint);
    let ready = wait_until_active(com, &endpoint).map_err(Verdict::Unavailable);
    StreamMode::ALL
        .into_iter()
        .map(|mode| {
            let result = ready.clone().and_then(|()| {
                // The engine may run on for a moment after the stream
                // before this one closed; only what does not stop is some
                // other program's.
                let mut idle = u32::MAX;
                for _ in 0..SETTLE {
                    let earlier = pulse.calls();
                    std::thread::sleep(QUIET);
                    idle = pulse.calls().wrapping_sub(earlier);
                    if idle == 0 {
                        break;
                    }
                }
                watch(com, &endpoint, mode, pulse)
                    .map(|(during, packets)| verdict(idle, during, packets))
                    .map_err(|error| {
                        if error.code() == AUDCLNT_E_RAW_MODE_UNSUPPORTED {
                            Verdict::NotOffered
                        } else {
                            not_opened(error.code().0 as u32, reason(&error))
                        }
                    })
            });
            ModeResult {
                mode,
                verdict: result.unwrap_or_else(|verdict| verdict),
            }
        })
        .collect()
}
