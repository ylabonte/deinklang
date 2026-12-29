//! The COM object the audio engine talks to, around [`crate::processing`].
//!
//! Microsoft's own effects derive from a C++ base class of the driver kit.
//! This does by hand what that class does, for the four interfaces Learn
//! requires of an effect ("Implementing Audio Processing Objects"):
//!
//! * `IAudioProcessingObject`: who are you, do you take this format.
//! * `IAudioProcessingObjectConfiguration`: a stream begins or ends
//!   (`LockForProcess`, `UnlockForProcess`).
//! * `IAudioProcessingObjectRT`: here is a block of audio (`APOProcess`),
//!   called on the engine's realtime thread between lock and unlock.
//! * `IAudioSystemEffects`: a marker without methods. Its successors `2`
//!   and `3` are answered as well, with empty lists of effects a user
//!   could switch: one installer (Somike) saw Windows 11 drop an effect
//!   that lacked them, others did not, and offering them costs nothing.
//!
//! **Aggregation.** The audio engine does not use the object on its own
//! but as a part of an object of the engine's ("aggregated": it passes an
//! outer `IUnknown` to `CreateInstance`; Learn, "Combine custom and
//! Windows APOs", says an effect must support that). The outer object then
//! speaks for the whole: `QueryInterface`, `AddRef` and `Release` of every
//! interface handed out go to it, and only one private `IUnknown`, given
//! to the outer object alone, counts references and answers for real. The
//! `#[implement]` macro of the `windows` crate cannot do that, hence the
//! hand-written vtables. An object that refused aggregation, or got the
//! forwarding wrong, has taken the microphone or the whole audio engine
//! down in other projects, so `tests/host.rs` exercises exactly this.
//!
//! The layout (one vtable pointer per interface at the head of a
//! `#[repr(C)]` struct, the owner found again by offset) follows the COM
//! layer of hush (MIT, see the README's third-party section).
//!
//! **Threads.** The engine calls lock, unlock and process one at a time
//! (process only between lock and unlock), which is what lets them share
//! [`Core`] without a lock. Everything another thread may ask at any time
//! (format questions, the delay) is answered from atomics.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::mem::offset_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Once, OnceLock};

use deinklang_windows::block::Counter;
use deinklang_windows::identity::{
    APO_FLAGS, CLSID, COPYRIGHT, FRIENDLY_NAME, MAJOR_VERSION, MINOR_VERSION,
};
use deinklang_windows::{Block, State, mapping};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOINTERFACE,
    E_OUTOFMEMORY, E_POINTER, ERROR_NOT_FOUND, HANDLE, S_FALSE, S_OK,
};
use windows::Win32::Media::Audio::Apo::{
    APO_CONNECTION_DESCRIPTOR, APO_CONNECTION_PROPERTY, APO_FLAG, APO_REG_PROPERTIES,
    APOERR_ALREADY_INITIALIZED, APOERR_ALREADY_UNLOCKED, APOERR_APO_LOCKED,
    APOERR_FORMAT_NOT_SUPPORTED, APOERR_INVALID_CONNECTION_FORMAT,
    APOERR_INVALID_OUTPUT_MAXFRAMECOUNT, APOERR_NOT_INITIALIZED, APOERR_NUM_CONNECTIONS_INVALID,
    AUDIO_SYSTEMEFFECT, AUDIO_SYSTEMEFFECT_STATE, AUDIOMEDIATYPE_EQUAL_FORMAT_DATA,
    AUDIOMEDIATYPE_EQUAL_FORMAT_TYPES, BUFFER_SILENT, BUFFER_VALID, IAudioMediaType,
    IAudioMediaType_Impl, IAudioProcessingObject, IAudioProcessingObject_Vtbl,
    IAudioProcessingObjectConfiguration, IAudioProcessingObjectConfiguration_Vtbl,
    IAudioProcessingObjectRT, IAudioProcessingObjectRT_Vtbl, IAudioSystemEffects,
    IAudioSystemEffects_Vtbl, IAudioSystemEffects2, IAudioSystemEffects2_Vtbl,
    IAudioSystemEffects3, IAudioSystemEffects3_Vtbl, UNCOMPRESSEDAUDIOFORMAT,
};
use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CoTaskMemAlloc, IClassFactory, IClassFactory_Impl};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows_core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, Ref, implement};

use crate::processing::{self, Core, Format, FormatAnswer, LockError};

/// The class identifier as COM wants it.
pub const CLASS: GUID = GUID::from_u128(CLSID);

/// The shared block of this process, mapped when the first object is
/// created and kept for good. `None` while it cannot be opened; the next
/// object tries again, and so does the next stream.
fn shared_block() -> Option<Block<'static>> {
    static BLOCK: OnceLock<Block<'static>> = OnceLock::new();
    if let Some(block) = BLOCK.get() {
        return Some(*block);
    }
    let block = mapping::open(&mapping::block_path()?).ok()?.keep();
    Some(*BLOCK.get_or_init(|| block))
}

/// Runs the body of a function the audio engine calls. A panic must not
/// travel on into the engine: it would end the process all sound of the
/// machine runs through.
fn guarded(body: impl FnOnce() -> HRESULT) -> HRESULT {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or(E_FAIL)
}

/// The object. `#[repr(C)]`, with the vtable pointers first: a pointer to
/// one of them is what COM calls an interface pointer.
#[repr(C)]
struct Object {
    apo: *const IAudioProcessingObject_Vtbl,
    realtime: *const IAudioProcessingObjectRT_Vtbl,
    configuration: *const IAudioProcessingObjectConfiguration_Vtbl,
    effects: *const IAudioSystemEffects3_Vtbl,
    /// The private `IUnknown` that owns the reference count.
    inner: *const IUnknown_Vtbl,
    references: AtomicU32,
    /// Who speaks for the object: the engine's outer object, or `inner` if
    /// the object stands alone. Not counted, as aggregation demands (the
    /// outer object outlives this one by owning it).
    outer: *mut c_void,
    /// Empty while there is none to be had. Anybody may look in here, but
    /// only creating the object and starting a stream try to fill it.
    block: OnceLock<Block<'static>>,
    initialized: AtomicBool,
    /// Format of the running stream; all 0 outside one.
    rate: AtomicU32,
    channels: AtomicU32,
    max_frames: AtomicU32,
    /// Only touched by lock, unlock and process, which the engine never
    /// runs at the same time.
    core: UnsafeCell<Core<'static>>,
}

impl Object {
    fn block(&self) -> Option<Block<'static>> {
        self.block.get().copied()
    }
}

const AT_APO: usize = offset_of!(Object, apo);
const AT_REALTIME: usize = offset_of!(Object, realtime);
const AT_CONFIGURATION: usize = offset_of!(Object, configuration);
const AT_EFFECTS: usize = offset_of!(Object, effects);
const AT_INNER: usize = offset_of!(Object, inner);

/// The object an interface pointer belongs to.
///
/// # Safety
///
/// `this` must be the interface pointer of a live [`Object`] for the
/// vtable pointer at offset `AT`.
unsafe fn object<'a, const AT: usize>(this: *mut c_void) -> &'a Object {
    // SAFETY: by the contract above, stepping back by the offset of the
    // field gives the object.
    unsafe { &*this.cast::<u8>().sub(AT).cast::<Object>() }
}

/// The `IUnknown` methods behind any interface pointer.
///
/// # Safety
///
/// `interface` must be a live COM interface pointer.
unsafe fn unknown<'a>(interface: *mut c_void) -> &'a IUnknown_Vtbl {
    // SAFETY: every COM interface starts with a pointer to a vtable that
    // starts with the three methods of IUnknown.
    unsafe { &**interface.cast::<*const IUnknown_Vtbl>() }
}

// The IUnknown of every interface the engine sees: all three methods go to
// whoever speaks for the object.

unsafe extern "system" fn outer_query<const AT: usize>(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: COM calls this with `this` as handed out; `outer` is live
    // for as long as the object is.
    unsafe {
        let outer = object::<AT>(this).outer;
        (unknown(outer).QueryInterface)(outer, iid, out)
    }
}

unsafe extern "system" fn outer_add_ref<const AT: usize>(this: *mut c_void) -> u32 {
    // SAFETY: as in `outer_query`.
    unsafe {
        let outer = object::<AT>(this).outer;
        (unknown(outer).AddRef)(outer)
    }
}

unsafe extern "system" fn outer_release<const AT: usize>(this: *mut c_void) -> u32 {
    // SAFETY: as in `outer_query`.
    unsafe {
        let outer = object::<AT>(this).outer;
        (unknown(outer).Release)(outer)
    }
}

const fn forwarding<const AT: usize>() -> IUnknown_Vtbl {
    IUnknown_Vtbl {
        QueryInterface: outer_query::<AT>,
        AddRef: outer_add_ref::<AT>,
        Release: outer_release::<AT>,
    }
}

// The private IUnknown.

unsafe extern "system" fn inner_query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is the inner interface pointer of a live object, and
    // the two pointers were checked.
    unsafe {
        *out = ptr::null_mut();
        let object = ptr::from_ref(object::<AT_INNER>(this)).cast_mut();
        let iid = *iid;
        let interface: *mut c_void = if iid == IUnknown::IID {
            (&raw mut (*object).inner).cast()
        } else if iid == IAudioProcessingObject::IID {
            (&raw mut (*object).apo).cast()
        } else if iid == IAudioProcessingObjectRT::IID {
            (&raw mut (*object).realtime).cast()
        } else if iid == IAudioProcessingObjectConfiguration::IID {
            (&raw mut (*object).configuration).cast()
        } else if iid == IAudioSystemEffects::IID
            || iid == IAudioSystemEffects2::IID
            || iid == IAudioSystemEffects3::IID
        {
            (&raw mut (*object).effects).cast()
        } else {
            return E_NOINTERFACE;
        };
        // Counted through the interface that goes out: for all but the
        // inner one that is the outer object's count, as it has to be.
        (unknown(interface).AddRef)(interface);
        *out = interface;
    }
    S_OK
}

unsafe extern "system" fn inner_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is the inner interface pointer of a live object.
    let object = unsafe { object::<AT_INNER>(this) };
    object.references.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn inner_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is the inner interface pointer of a live object.
    let object = unsafe { object::<AT_INNER>(this) };
    let remaining = object.references.fetch_sub(1, Ordering::AcqRel) - 1;
    if remaining == 0 {
        let object = ptr::from_ref(object).cast_mut();
        // SAFETY: the object was made by `Box::into_raw` in
        // `create_instance`, and the last reference is gone.
        let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(object) })));
    }
    remaining
}

static INNER: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: inner_query,
    AddRef: inner_add_ref,
    Release: inner_release,
};

// IAudioProcessingObject

/// Nothing to reset: the chain is built anew with every stream.
unsafe extern "system" fn reset(_this: *mut c_void) -> HRESULT {
    S_OK
}

unsafe extern "system" fn get_latency(this: *mut c_void, time: *mut i64) -> HRESULT {
    if time.is_null() {
        return E_POINTER;
    }
    guarded(|| {
        // SAFETY: `this` is the object's interface pointer, `time` was
        // checked.
        unsafe {
            let object = object::<AT_APO>(this);
            *time = processing::latency(object.block(), object.rate.load(Ordering::Relaxed));
        }
        S_OK
    })
}

fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut units = [0; N];
    // The last unit stays zero as the terminator.
    for (unit, character) in units[..N - 1].iter_mut().zip(text.encode_utf16()) {
        *unit = character;
    }
    units
}

/// What the object says about itself. The setup writes the same into the
/// registry (`deinklang_apo_setup::install::registration`).
pub fn registration_properties() -> APO_REG_PROPERTIES {
    APO_REG_PROPERTIES {
        clsid: CLASS,
        Flags: APO_FLAG(APO_FLAGS as i32),
        szFriendlyName: wide(FRIENDLY_NAME),
        szCopyrightInfo: wide(COPYRIGHT),
        u32MajorVersion: MAJOR_VERSION,
        u32MinorVersion: MINOR_VERSION,
        u32MinInputConnections: 1,
        u32MaxInputConnections: 1,
        u32MinOutputConnections: 1,
        u32MaxOutputConnections: 1,
        u32MaxInstances: u32::MAX,
        u32NumAPOInterfaces: 1,
        iidAPOInterfaceList: [IAudioProcessingObject::IID],
    }
}

unsafe extern "system" fn get_registration_properties(
    _this: *mut c_void,
    out: *mut *mut APO_REG_PROPERTIES,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    guarded(|| {
        // SAFETY: `out` was checked. The caller frees the memory with
        // `CoTaskMemFree`, which is why it comes from `CoTaskMemAlloc`.
        unsafe {
            *out = ptr::null_mut();
            let properties =
                CoTaskMemAlloc(size_of::<APO_REG_PROPERTIES>()).cast::<APO_REG_PROPERTIES>();
            if properties.is_null() {
                return E_OUTOFMEMORY;
            }
            properties.write(registration_properties());
            *out = properties;
        }
        S_OK
    })
}

/// The engine passes a description of the endpoint here (one of several
/// versions of `APOInitSystemEffects`). The object needs none of it: it
/// does the same on every microphone.
unsafe extern "system" fn initialize(this: *mut c_void, _size: u32, _data: *const u8) -> HRESULT {
    guarded(|| {
        // SAFETY: `this` is the object's interface pointer.
        let object = unsafe { object::<AT_APO>(this) };
        if object.rate.load(Ordering::Relaxed) != 0 {
            return APOERR_APO_LOCKED;
        }
        if object.initialized.swap(true, Ordering::Relaxed) {
            return APOERR_ALREADY_INITIALIZED;
        }
        if let Some(block) = object.block() {
            block.count(Counter::Initialized);
        }
        S_OK
    })
}

/// What a media type says about itself, if it is uncompressed audio.
fn uncompressed(media_type: &IAudioMediaType) -> Option<UNCOMPRESSEDAUDIOFORMAT> {
    let mut format = UNCOMPRESSEDAUDIOFORMAT::default();
    // SAFETY: a live interface and a place for the answer.
    unsafe { media_type.GetUncompressedAudioFormat(&mut format) }.ok()?;
    Some(format)
}

fn format(format: &UNCOMPRESSEDAUDIOFORMAT) -> Format {
    Format {
        float: format.guidFormatType == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        bytes_per_sample: format.dwBytesPerSampleContainer,
        valid_bits: format.dwValidBitsPerSample,
        channels: format.dwSamplesPerFrame,
        rate: format.fFramesPerSecond,
    }
}

fn format_of(media_type: &IAudioMediaType) -> Option<Format> {
    uncompressed(media_type).as_ref().map(format)
}

/// `WAVE_FORMAT_EXTENSIBLE` of `mmreg.h`: the format is told by the fields
/// that follow the basic ones.
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// A format the object makes up in order to suggest it. Microsoft's
/// effects get theirs from a function of the driver kit's library
/// (`CreateAudioMediaTypeFromUncompressedAudioFormat`); the interface is
/// an ordinary one with four methods (`audiomediatype.h`), and this object
/// is used on its own, so the `windows` crate can write its vtable.
#[implement(IAudioMediaType)]
struct Suggestion {
    format: UNCOMPRESSEDAUDIOFORMAT,
    /// The same format the way older interfaces describe it.
    wave: WAVEFORMATEXTENSIBLE,
}

impl Suggestion {
    /// 32-bit float with `channels` channels, placed as `mask` says, at
    /// `rate` frames per second.
    fn float(channels: u32, mask: u32, rate: f32) -> Self {
        const BYTES: u32 = size_of::<f32>() as u32;
        let frame = channels * BYTES;
        Self {
            format: UNCOMPRESSEDAUDIOFORMAT {
                guidFormatType: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
                dwSamplesPerFrame: channels,
                dwBytesPerSampleContainer: BYTES,
                dwValidBitsPerSample: BYTES * 8,
                fFramesPerSecond: rate,
                dwChannelMask: mask,
            },
            // The fields as Learn's "WAVEFORMATEXTENSIBLE" defines them.
            // Channels and rate are within what `Format::supported`
            // allows, so the narrower fields hold them.
            wave: WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_EXTENSIBLE,
                    nChannels: channels as u16,
                    nSamplesPerSec: rate as u32,
                    nAvgBytesPerSec: rate as u32 * frame,
                    nBlockAlign: frame as u16,
                    wBitsPerSample: (BYTES * 8) as u16,
                    // What follows the basic fields: 22 bytes.
                    cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
                },
                Samples: WAVEFORMATEXTENSIBLE_0 {
                    wValidBitsPerSample: (BYTES * 8) as u16,
                },
                dwChannelMask: mask,
                SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
            },
        }
    }
}

impl IAudioMediaType_Impl for Suggestion_Impl {
    fn IsCompressedFormat(&self) -> windows_core::Result<BOOL> {
        Ok(false.into())
    }

    /// In which respects `other` is the same format, as flags.
    fn IsEqual(&self, other: Ref<IAudioMediaType>) -> windows_core::Result<u32> {
        let theirs = other
            .as_ref()
            .and_then(uncompressed)
            .ok_or(windows_core::Error::from_hresult(E_INVALIDARG))?;
        let ours = &self.format;
        let mut flags = 0;
        if theirs.guidFormatType == ours.guidFormatType {
            flags |= AUDIOMEDIATYPE_EQUAL_FORMAT_TYPES;
            if theirs.dwSamplesPerFrame == ours.dwSamplesPerFrame
                && theirs.dwBytesPerSampleContainer == ours.dwBytesPerSampleContainer
                && theirs.dwValidBitsPerSample == ours.dwValidBitsPerSample
                && theirs.fFramesPerSecond == ours.fFramesPerSecond
                && theirs.dwChannelMask == ours.dwChannelMask
            {
                flags |= AUDIOMEDIATYPE_EQUAL_FORMAT_DATA;
            }
        }
        Ok(flags)
    }

    /// Valid for as long as the media type is.
    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
        (&raw const self.wave.Format).cast_mut()
    }

    fn GetUncompressedAudioFormat(
        &self,
        out: *mut UNCOMPRESSEDAUDIOFORMAT,
    ) -> windows_core::Result<()> {
        if out.is_null() {
            return Err(windows_core::Error::from_hresult(E_POINTER));
        }
        // SAFETY: checked; the caller passes a place for the answer.
        unsafe { out.write(self.format) };
        Ok(())
    }
}

/// `IsInputFormatSupported` and `IsOutputFormatSupported`, which are the
/// same question for an object whose output has the shape of its input.
/// The decision is [`processing::format_answer`]:
///
/// * `S_OK` with the requested format if the object takes it.
/// * `S_FALSE` with another format if it does not: the one of its other
///   side where the engine has settled on one, else 32-bit float in the
///   shape that was asked for.
/// * `APOERR_FORMAT_NOT_SUPPORTED` if there is nothing to suggest. `out`
///   is left as it was then, as Learn says of this answer.
unsafe extern "system" fn is_format_supported(
    this: *mut c_void,
    opposite: *mut c_void,
    requested: *mut c_void,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    guarded(|| {
        // SAFETY: `this` is the object's interface pointer and `out` was
        // checked; the others are null or live interface pointers, which
        // `from_raw_borrowed` tells apart.
        unsafe {
            let Some(requested) = IAudioMediaType::from_raw_borrowed(&requested) else {
                return E_POINTER;
            };
            let opposite = IAudioMediaType::from_raw_borrowed(&opposite);
            let asked = uncompressed(requested);
            let asked_format = asked.as_ref().map(format);
            let other_format = opposite.map(format_of);
            let answer = processing::format_answer(
                asked_format.as_ref(),
                other_format.as_ref().map(Option::as_ref),
            );
            if answer != FormatAnswer::Accepted
                && let Some(block) = object::<AT_APO>(this).block()
            {
                block.count(Counter::Rejected);
            }
            // In each case the caller gets a reference of its own.
            match (answer, opposite) {
                (FormatAnswer::Accepted, _) => {
                    *out = requested.clone().into_raw();
                    S_OK
                }
                (FormatAnswer::Opposite, Some(opposite)) => {
                    *out = opposite.clone().into_raw();
                    S_FALSE
                }
                (FormatAnswer::Suggested(suggested), _) => {
                    let mask = asked.map_or(0, |asked| asked.dwChannelMask);
                    let suggestion: IAudioMediaType =
                        Suggestion::float(suggested.channels, mask, suggested.rate).into();
                    *out = suggestion.into_raw();
                    S_FALSE
                }
                _ => APOERR_FORMAT_NOT_SUPPORTED,
            }
        }
    })
}

unsafe extern "system" fn get_input_channel_count(this: *mut c_void, out: *mut u32) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is the object's interface pointer, `out` was checked.
    unsafe {
        let channels = object::<AT_APO>(this).channels.load(Ordering::Relaxed);
        if channels == 0 {
            // Known only while a stream runs.
            return APOERR_NOT_INITIALIZED;
        }
        *out = channels;
    }
    S_OK
}

static APO: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: forwarding::<AT_APO>(),
    Reset: reset,
    GetLatency: get_latency,
    GetRegistrationProperties: get_registration_properties,
    Initialize: initialize,
    IsInputFormatSupported: is_format_supported,
    IsOutputFormatSupported: is_format_supported,
    GetInputChannelCount: get_input_channel_count,
};

// IAudioProcessingObjectConfiguration

/// The one input and the one output of a stream, if that is what the
/// engine passed.
///
/// # Safety
///
/// The pointers must be null or point to as many descriptor pointers as
/// the counts say.
unsafe fn connections<'a, T>(
    inputs: u32,
    input: *const *const T,
    outputs: u32,
    output: *const *const T,
) -> Option<(&'a T, &'a T)> {
    if inputs != 1 || outputs != 1 || input.is_null() || output.is_null() {
        return None;
    }
    // SAFETY: one pointer each, by the contract above.
    unsafe { Some(((*input).as_ref()?, (*output).as_ref()?)) }
}

unsafe extern "system" fn lock_for_process(
    this: *mut c_void,
    inputs: u32,
    input: *const *const APO_CONNECTION_DESCRIPTOR,
    outputs: u32,
    output: *const *const APO_CONNECTION_DESCRIPTOR,
) -> HRESULT {
    let result = guarded(|| {
        // SAFETY: `this` is the object's interface pointer; the engine
        // passes descriptors as counted, and does not call lock while
        // unlock or process run (see the module documentation).
        unsafe {
            let object = object::<AT_CONFIGURATION>(this);
            if !object.initialized.load(Ordering::Relaxed) {
                return APOERR_NOT_INITIALIZED;
            }
            let Some((input, output)) = connections(inputs, input, outputs, output) else {
                return APOERR_NUM_CONNECTIONS_INVALID;
            };
            let formats = (
                input.pFormat.as_ref().and_then(format_of),
                output.pFormat.as_ref().and_then(format_of),
            );
            let (Some(format), Some(output_format)) = formats else {
                return APOERR_INVALID_CONNECTION_FORMAT;
            };
            if !format.same_shape(&output_format) || !output_format.supported() {
                return APOERR_INVALID_CONNECTION_FORMAT;
            }
            if output.u32MaxFrameCount < input.u32MaxFrameCount {
                return APOERR_INVALID_OUTPUT_MAXFRAMECOUNT;
            }
            let max_frames = input.u32MaxFrameCount;
            let core = &mut *object.core.get();
            if core.needs_block()
                && let Some(block) = shared_block()
            {
                // It was missing or damaged when the object was made, and
                // this is the last moment at which a file may be opened. Not
                // for a stream that runs: it goes on without, and the delay
                // reported for it goes by this block.
                core.connect(*object.block.get_or_init(|| block));
            }
            match core.lock(&format, max_frames, GetCurrentProcessId()) {
                Ok(()) => {
                    object.channels.store(format.channels, Ordering::Relaxed);
                    object.max_frames.store(max_frames, Ordering::Relaxed);
                    object.rate.store(format.rate as u32, Ordering::Relaxed);
                    S_OK
                }
                Err(LockError::AlreadyLocked) => APOERR_APO_LOCKED,
                Err(LockError::Format) => APOERR_INVALID_CONNECTION_FORMAT,
                Err(LockError::FrameCount) => E_INVALIDARG,
                Err(LockError::OutOfMemory) => E_OUTOFMEMORY,
            }
        }
    });
    if result.is_err() {
        // SAFETY: `this` is the object's interface pointer.
        if let Some(block) = unsafe { object::<AT_CONFIGURATION>(this) }.block() {
            block.set_error(result.0 as u32);
        }
    }
    result
}

unsafe extern "system" fn unlock_for_process(this: *mut c_void) -> HRESULT {
    guarded(|| {
        // SAFETY: `this` is the object's interface pointer, and the engine
        // does not call unlock while lock or process run.
        unsafe {
            let object = object::<AT_CONFIGURATION>(this);
            object.rate.store(0, Ordering::Relaxed);
            object.channels.store(0, Ordering::Relaxed);
            object.max_frames.store(0, Ordering::Relaxed);
            if (*object.core.get()).unlock() {
                S_OK
            } else {
                APOERR_ALREADY_UNLOCKED
            }
        }
    })
}

static CONFIGURATION: IAudioProcessingObjectConfiguration_Vtbl =
    IAudioProcessingObjectConfiguration_Vtbl {
        base__: forwarding::<AT_CONFIGURATION>(),
        LockForProcess: lock_for_process,
        UnlockForProcess: unlock_for_process,
    };

// IAudioProcessingObjectRT

/// One block of audio. Realtime: see [`Core::process`]. There is no way to
/// report an error from here: whatever is wrong with what the engine
/// passes, the function returns without touching it, and if the
/// processing fails, the output holds the input.
unsafe extern "system" fn process(
    this: *mut c_void,
    inputs: u32,
    input: *const *const APO_CONNECTION_PROPERTY,
    outputs: u32,
    output: *mut *mut APO_CONNECTION_PROPERTY,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `this` is the object's interface pointer. The engine
        // passes connections as counted, with buffers of at least the
        // frame count announced at lock, and does not call process while
        // lock or unlock run.
        unsafe {
            let object = object::<AT_REALTIME>(this);
            let Some((input, _)) = connections(inputs, input, outputs, output.cast_const().cast())
            else {
                return;
            };
            // A copy: input and output may be one and the same.
            let input = *input;
            let output = &mut **output;
            let channels = object.channels.load(Ordering::Relaxed) as usize;
            let frames = input
                .u32ValidFrameCount
                .min(object.max_frames.load(Ordering::Relaxed));
            let samples = frames as usize * channels;
            let source = input.pBuffer as *const f32;
            let destination = output.pBuffer as *mut f32;
            if destination.is_null() || channels == 0 {
                return;
            }

            // A silent buffer may hold anything; it stands for zeros.
            let silent = input.u32BufferFlags == BUFFER_SILENT || source.is_null();
            if silent {
                ptr::write_bytes(destination, 0, samples);
            } else if !ptr::eq(source, destination.cast_const()) {
                // The engine may as well work in place; if it does not,
                // the buffers are still not promised to be apart.
                ptr::copy(source, destination, samples);
            }
            let buffer = std::slice::from_raw_parts_mut(destination, samples);
            let state = (*object.core.get()).process(buffer);

            output.u32ValidFrameCount = frames;
            // The chain still lets out what it holds back (its delay)
            // when the input falls silent; everything else turns silence
            // into silence.
            output.u32BufferFlags = if silent && state != Some(State::Chain) {
                BUFFER_SILENT
            } else {
                BUFFER_VALID
            };
        }
    }));
}

/// As many frames out as in, always.
unsafe extern "system" fn same_frames(_this: *mut c_void, frames: u32) -> u32 {
    frames
}

static REALTIME: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl {
    base__: forwarding::<AT_REALTIME>(),
    APOProcess: process,
    CalcInputFrames: same_frames,
    CalcOutputFrames: same_frames,
};

// IAudioSystemEffects, 2 and 3

/// The effects a program can ask about: none are announced. (Naming noise
/// suppression here would let voice chats switch their own off; that
/// needs the object to report what is really switched on, and is left for
/// later.)
unsafe extern "system" fn get_effects_list(
    _this: *mut c_void,
    effects: *mut *mut GUID,
    count: *mut u32,
    _changed: HANDLE,
) -> HRESULT {
    if effects.is_null() || count.is_null() {
        return E_POINTER;
    }
    // SAFETY: both were checked.
    unsafe {
        *effects = ptr::null_mut();
        *count = 0;
    }
    S_OK
}

/// The effects the user can switch in the Windows settings: none.
unsafe extern "system" fn get_controllable_effects_list(
    _this: *mut c_void,
    effects: *mut *mut AUDIO_SYSTEMEFFECT,
    count: *mut u32,
    _changed: HANDLE,
) -> HRESULT {
    if effects.is_null() || count.is_null() {
        return E_POINTER;
    }
    // SAFETY: both were checked.
    unsafe {
        *effects = ptr::null_mut();
        *count = 0;
    }
    S_OK
}

/// There is no effect to switch, whichever is asked for.
unsafe extern "system" fn set_effect_state(
    _this: *mut c_void,
    _effect: GUID,
    _state: AUDIO_SYSTEMEFFECT_STATE,
) -> HRESULT {
    ERROR_NOT_FOUND.to_hresult()
}

static EFFECTS: IAudioSystemEffects3_Vtbl = IAudioSystemEffects3_Vtbl {
    base__: IAudioSystemEffects2_Vtbl {
        base__: IAudioSystemEffects_Vtbl {
            base__: forwarding::<AT_EFFECTS>(),
        },
        GetEffectsList: get_effects_list,
    },
    GetControllableSystemEffectsList: get_controllable_effects_list,
    SetAudioSystemEffectState: set_effect_state,
};

/// Creates an object, alone or as a part of `outer`, and hands out the
/// interface `iid`.
///
/// # Safety
///
/// `iid` and `out` must be null or valid; `outer` must be null or a live
/// `IUnknown` that outlives the object.
unsafe fn create_instance(outer: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: the pointers were checked; the object is live until its
    // last reference goes.
    unsafe {
        *out = ptr::null_mut();
        // The outer object must get the private IUnknown and nothing
        // else: any other interface would lead straight back to itself.
        if !outer.is_null() && *iid != IUnknown::IID {
            return CLASS_E_NOAGGREGATION;
        }
        let block = shared_block();
        let object = Box::into_raw(Box::new(Object {
            apo: &APO,
            realtime: &REALTIME,
            configuration: &CONFIGURATION,
            effects: &EFFECTS,
            inner: &INNER,
            references: AtomicU32::new(1),
            outer: ptr::null_mut(),
            block: block.map_or_else(OnceLock::new, OnceLock::from),
            initialized: AtomicBool::new(false),
            rate: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            max_frames: AtomicU32::new(0),
            core: UnsafeCell::new(Core::new(block)),
        }));
        let inner: *mut c_void = (&raw mut (*object).inner).cast();
        (*object).outer = if outer.is_null() { inner } else { outer };
        if let Some(block) = block {
            block.count(Counter::Created);
            if !outer.is_null() {
                block.count(Counter::Aggregated);
            }
        }
        let result = inner_query(inner, iid, out);
        // Gives up the reference from creating; if the interface is not
        // one of the object's, that was the only one and the object goes.
        inner_release(inner);
        result
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        object: *mut *mut c_void,
    ) -> windows_core::Result<()> {
        let outer = outer.as_ref().map_or(ptr::null_mut(), Interface::as_raw);
        // SAFETY: COM passes valid pointers, and an outer object that
        // lives longer than what it aggregates.
        guarded(|| unsafe { create_instance(outer, iid, object) }).ok()
    }

    /// The library never unloads, so there is nothing to hold on to.
    fn LockServer(&self, _lock: BOOL) -> windows_core::Result<()> {
        Ok(())
    }
}

/// Hands out the class factory: what COM calls to get at the class in
/// this library.
///
/// # Safety
///
/// The pointers must be null or valid, as COM guarantees.
#[cfg_attr(not(target_env = "msvc"), unsafe(export_name = "DllGetClassObject"))]
pub unsafe extern "system" fn get_class_object(
    class: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if class.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // The default reaction to a panic is to write a message to a console
    // the audio engine does not have; formatting it allocates.
    static QUIET: Once = Once::new();
    QUIET.call_once(|| std::panic::set_hook(Box::new(|_| {})));

    guarded(|| {
        // SAFETY: the pointers were checked.
        unsafe {
            *out = ptr::null_mut();
            if *class != CLASS {
                return CLASS_E_CLASSNOTAVAILABLE;
            }
            let factory: IClassFactory = Factory.into();
            factory.query(iid, out)
        }
    })
}

/// Whether COM may unload the library: never. The audio engine keeps
/// threads that have run code in here, and the shared block stays mapped.
#[cfg_attr(not(target_env = "msvc"), unsafe(export_name = "DllCanUnloadNow"))]
pub extern "system" fn can_unload_now() -> HRESULT {
    S_FALSE
}

// The names COM looks for, where Microsoft's linker is used. That one wants
// them marked PRIVATE (left out of the import library, so that no program
// links to them by mistake) and warns otherwise (LNK4104). rustc exports
// every function that carries such a name and cannot mark it
// (https://github.com/rust-lang/rust/issues/164755), and a second, marked
// export of the same name would be the next warning (LNK4197). So here the
// functions keep names of their own, rustc does not know of these two, and
// build.rs exports them. Can go once rustc marks them itself. The first
// line of each says that the name is a public one (2) of a function (32).
#[cfg(target_env = "msvc")]
std::arch::global_asm!(
    ".def DllGetClassObject; .scl 2; .type 32; .endef",
    ".globl DllGetClassObject",
    "DllGetClassObject:",
    "jmp {get_class_object}",
    ".def DllCanUnloadNow; .scl 2; .type 32; .endef",
    ".globl DllCanUnloadNow",
    "DllCanUnloadNow:",
    "jmp {can_unload_now}",
    get_class_object = sym get_class_object,
    can_unload_now = sym can_unload_now,
);
