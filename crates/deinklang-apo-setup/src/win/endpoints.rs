//! The microphones Windows knows, from its audio API.

use std::io;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, DEVICE_STATEMASK_ALL, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    eCapture, eCommunications, eConsole,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Variant::VT_LPWSTR;

use crate::endpoint::{Endpoint, NO_NAME, Presence};

/// That COM can be used, which the audio API needs. There is no other way to
/// come by one than [`initialize_com`], and whatever asks for microphones or
/// records from them wants to see it. So the compiler refuses what would fail
/// at run time: `uninstall` once left it out, and Windows then said of every
/// microphone that it was not there.
///
/// It may be handed on to threads that ask for no kind of COM themselves: they
/// share that of the process.
#[derive(Clone, Copy, Debug)]
pub struct Com(());

/// Makes COM usable on this thread.
///
/// Nothing takes it back, and a thread that ends leaves it behind in the
/// process. So it is for the few threads a program has for this, and not for
/// one that is made anew with every question.
pub fn initialize_com() -> windows::core::Result<Com> {
    // SAFETY: nothing is passed, and nothing that was made with it can
    // outlive it, because it is never taken back.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    Ok(Com(()))
}

pub fn enumerator(_: Com) -> windows::core::Result<IMMDeviceEnumerator> {
    // SAFETY: a class and an interface that belong together.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// The name Windows shows for a device, such as "Microphone (USB Audio)".
fn friendly_name(device: &IMMDevice) -> Option<String> {
    // SAFETY: plain COM calls. The value is only read as the string its
    // type says it is, and cleared afterwards.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let mut value = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let name = {
            let inner = &value.Anonymous.Anonymous;
            (inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null())
                .then(|| inner.Anonymous.pwszVal.to_string().ok())
                .flatten()
        };
        let _ = PropVariantClear(&mut value);
        name
    }
}

/// The microphone a voice chat gets that names none, or else the one that any
/// program gets; none if Windows has no such.
pub fn default_capture(com: Com) -> Option<String> {
    let of = |role| {
        // SAFETY: plain COM calls on live interfaces; the identifier is freed
        // as the API asks.
        unsafe {
            let device = enumerator(com)?.GetDefaultAudioEndpoint(eCapture, role)?;
            let raw = device.GetId()?;
            let id = raw.to_string();
            CoTaskMemFree(Some(raw.as_ptr().cast()));
            windows::core::Result::Ok(id.ok())
        }
    };
    [eCommunications, eConsole]
        .into_iter()
        .find_map(|role| of(role).ok()?)
}

/// All capture endpoints, also the ones that are disabled or unplugged, so
/// that the user sees why one cannot be chosen.
pub fn capture(com: Com) -> io::Result<Vec<Endpoint>> {
    // SAFETY: plain COM calls on live interfaces; the identifier is freed
    // as the API asks.
    unsafe {
        let devices =
            enumerator(com)?.EnumAudioEndpoints(eCapture, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
        let mut endpoints = Vec::new();
        for index in 0..devices.GetCount()? {
            let device = devices.Item(index)?;
            let raw = device.GetId()?;
            let id = raw.to_string();
            CoTaskMemFree(Some(raw.as_ptr().cast()));
            let id = id.map_err(io::Error::other)?;
            endpoints.push(Endpoint {
                name: friendly_name(&device).unwrap_or_else(|| NO_NAME.to_owned()),
                presence: Presence::from_state(device.GetState()?.0),
                id,
            });
        }
        // The API's order is not promised to be the same twice, and the
        // user chooses by number.
        endpoints.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        Ok(endpoints)
    }
}
