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
use crate::selftest::{ModeResult, StreamMode, Verdict, verdict};

/// How long the object is watched before a stream is opened, to see
/// whether some other program keeps it busy.
const QUIET: Duration = Duration::from_millis(300);

/// How often to wait that long for the object to fall idle.
const SETTLE: u32 = 10;

/// How long a test stream runs.
const OPEN: Duration = Duration::from_millis(700);

/// How long the microphone gets to come back after the audio services
/// started.
const PATIENCE: Duration = Duration::from_secs(20);

/// The stream's buffer: 100 ms, in units of 100 ns.
const BUFFER: i64 = 1_000_000;

/// Waits until the audio service offers the endpoint as active.
fn wait_until_active(endpoint: &HSTRING) -> windows::core::Result<()> {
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
                return Err(windows::core::Error::new(
                    E_ACCESSDENIED,
                    "the microphone is not active (unplugged or disabled)",
                ));
            }
            Err(error) if start.elapsed() > PATIENCE => return Err(error),
            _ => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// Records from the endpoint for a moment and returns how many blocks the
/// object processed in that time.
fn record(endpoint: &HSTRING, mode: StreamMode, block: Block) -> windows::core::Result<u32> {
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

        let before = block.status();
        client.Start()?;
        let start = Instant::now();
        while start.elapsed() < OPEN {
            std::thread::sleep(Duration::from_millis(20));
            // Takes what arrived, as a program would; the contents do not
            // matter.
            while capture.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let mut frames = 0;
                let mut flags = 0;
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                capture.ReleaseBuffer(frames)?;
            }
        }
        let during = block.status().calls_since(&before);
        client.Stop()?;
        Ok(during)
    }
}

fn reason(error: &windows::core::Error) -> String {
    if error.code() == AUDCLNT_E_RAW_MODE_UNSUPPORTED {
        "the microphone offers no raw mode".to_owned()
    } else if error.code() == E_ACCESSDENIED {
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
    let ready = wait_until_active(&endpoint);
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
                Ok((idle, record(&endpoint, mode, block)?))
            });
            ModeResult {
                mode,
                verdict: match result {
                    Ok((idle, during)) => verdict(idle, during),
                    Err(error) => Verdict::Unavailable(reason(&error)),
                },
            }
        })
        .collect()
}
