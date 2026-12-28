//! The self-test's streams: opens a microphone the way programs do and
//! watches whether the processing object runs meanwhile.

use std::time::{Duration, Instant};

use deinklang_windows::Block;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Media::Audio::{
    AUDCLNT_E_RAW_MODE_UNSUPPORTED, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMOPTIONS_NONE,
    AUDCLNT_STREAMOPTIONS_RAW, AudioCategory_Communications, AudioCategory_Other,
    AudioClientProperties, DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient2,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows::core::HSTRING;

use super::endpoints::enumerator;
use crate::selftest::{ModeResult, StreamFault, StreamMode, Verdict, verdict};

/// How long the object is watched before a stream is opened, to see
/// whether some other program keeps it busy.
const QUIET: Duration = Duration::from_millis(300);

/// How often to wait that long for the object to fall idle.
const SETTLE: u32 = 10;

/// How long a test stream runs.
const OPEN: Duration = Duration::from_millis(700);

/// How long an ordinary recording may take to deliver its first sound.
const FIRST_SOUND: Duration = Duration::from_secs(3);

/// How long the microphone gets to come back after the audio services
/// started.
const PATIENCE: Duration = Duration::from_secs(20);

/// The stream's buffer: 100 ms, in units of 100 ns.
const BUFFER: i64 = 1_000_000;

/// Waits until the audio service offers the endpoint as active; otherwise
/// returns the reason for the user.
fn wait_until_active(endpoint: &HSTRING) -> Result<(), String> {
    let start = Instant::now();
    loop {
        // SAFETY: plain COM calls; the identifier is valid for the call.
        let active = unsafe {
            enumerator()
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

/// Records from the endpoint until `enough` says so, which is asked every
/// 20 ms with the time that passed and the number of frames that arrived.
/// `started` is called right before the stream starts.
fn record(
    endpoint: &HSTRING,
    mode: StreamMode,
    started: impl FnOnce(),
    mut enough: impl FnMut(Duration, u64) -> bool,
) -> windows::core::Result<()> {
    // SAFETY: plain COM calls on live interfaces, in the order the audio
    // API asks for; the mix format is freed as it asks.
    unsafe {
        let device = enumerator()?.GetDevice(endpoint)?;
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
        let format = client.GetMixFormat()?;
        let initialized = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER, 0, format, None);
        CoTaskMemFree(Some(format.cast_const().cast()));
        initialized?;
        let capture: IAudioCaptureClient = client.GetService()?;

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
                arrived += u64::from(frames);
            }
        }
        client.Stop()
    }
}

/// Whether the endpoint can be recorded from: opens it the way an ordinary
/// program does and waits for the first sound. Silence counts, as long as
/// it arrives.
pub fn deliver(endpoint: &str) -> Result<(), StreamFault> {
    let mut delivered = false;
    let recorded = record(
        &HSTRING::from(endpoint),
        StreamMode::Default,
        || {},
        |elapsed, arrived| {
            delivered = arrived > 0;
            delivered || elapsed > FIRST_SOUND
        },
    );
    match recorded {
        Ok(()) if delivered => Ok(()),
        Ok(()) => Err(StreamFault::Unavailable(
            "it opens, but nothing arrives from it".to_owned(),
        )),
        Err(error) if error.code() == E_ACCESSDENIED => Err(StreamFault::Denied(reason(&error))),
        Err(error) => Err(StreamFault::Unavailable(reason(&error))),
    }
}

/// Records for a moment and returns how many blocks the object processed in
/// that time.
fn watch(endpoint: &HSTRING, mode: StreamMode, block: Block) -> windows::core::Result<u32> {
    let mut before = block.status();
    record(
        endpoint,
        mode,
        || before = block.status(),
        |elapsed, _| elapsed >= OPEN,
    )?;
    Ok(block.status().calls_since(&before))
}

fn reason(error: &windows::core::Error) -> String {
    if error.code() == E_ACCESSDENIED {
        format!(
            "Windows denies access to the microphone ({}); see Settings > Privacy & security > \
             Microphone > Let desktop apps access your microphone",
            error.message()
        )
    } else {
        format!("{} ({:#010X})", error.message(), error.code().0)
    }
}

/// Opens the endpoint in each of the four ways and judges each.
pub fn test(endpoint: &str, block: Block) -> Vec<ModeResult> {
    let endpoint = HSTRING::from(endpoint);
    let ready = wait_until_active(&endpoint).map_err(Verdict::Unavailable);
    StreamMode::ALL
        .into_iter()
        .map(|mode| {
            let result = ready.clone().and_then(|()| {
                // The engine may run on for a moment after the stream
                // before this one closed; only what does not stop is some
                // other program's.
                let mut idle = u32::MAX;
                for _ in 0..SETTLE {
                    let earlier = block.status();
                    std::thread::sleep(QUIET);
                    idle = block.status().calls_since(&earlier);
                    if idle == 0 {
                        break;
                    }
                }
                watch(&endpoint, mode, block)
                    .map(|during| verdict(idle, during))
                    .map_err(|error| {
                        if error.code() == AUDCLNT_E_RAW_MODE_UNSUPPORTED {
                            Verdict::NotOffered
                        } else {
                            Verdict::Unavailable(reason(&error))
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
