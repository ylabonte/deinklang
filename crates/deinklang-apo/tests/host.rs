//! Plays the audio engine: loads the built library and drives the object
//! through COM in the order `audiodg.exe` does, alone and as a part of
//! another object.
//!
//! This is as close as a test gets without a sound card (the machines that
//! run it have none). What it cannot show is whether Windows chooses to
//! load the library; `deinklang-apo-setup selftest` answers that on a real
//! machine.
#![cfg(windows)]

use std::cell::Cell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use deinklang_dsp::{Calibration, Macros, Settings};
use deinklang_windows::block::{Counter, FrameReader, PROBE_GAIN};
use deinklang_windows::identity::{
    APO_FLAGS, BLOCK_PATH_VARIABLE, CLSID, COPYRIGHT, DLL_NAME, FRIENDLY_NAME,
    IID_AUDIO_PROCESSING_OBJECT,
};
use deinklang_windows::{Block, Control, Mode, State, mapping};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOINTERFACE, E_POINTER, ERROR_NOT_FOUND,
    HANDLE, S_FALSE, S_OK,
};
use windows::Win32::Media::Audio::Apo::{
    APO_CONNECTION_DESCRIPTOR, APO_CONNECTION_PROPERTY, APOERR_ALREADY_INITIALIZED,
    APOERR_ALREADY_UNLOCKED, APOERR_APO_LOCKED, APOERR_FORMAT_NOT_SUPPORTED,
    APOERR_INVALID_CONNECTION_FORMAT, APOERR_NOT_INITIALIZED, APOERR_NUM_CONNECTIONS_INVALID,
    AUDIO_SYSTEMEFFECT, AUDIO_SYSTEMEFFECT_STATE_ON, BUFFER_SILENT, BUFFER_VALID, IAudioMediaType,
    IAudioMediaType_Impl, IAudioProcessingObject, IAudioProcessingObjectConfiguration,
    IAudioProcessingObjectRT, IAudioSystemEffects, IAudioSystemEffects2, IAudioSystemEffects3,
    UNCOMPRESSEDAUDIOFORMAT,
};
use windows::Win32::Media::Audio::WAVEFORMATEX;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{HSTRING, s};
use windows_core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, Ref, implement};

/// `KSDATAFORMAT_SUBTYPE_PCM` (`ksmedia.h`): integer samples.
const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

const CLASS: GUID = GUID::from_u128(CLSID);

type GetClassObject =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnloadNow = unsafe extern "system" fn() -> HRESULT;
/// What `GetProcAddress` returns: a function of a signature it cannot know.
type Export = unsafe extern "system" fn() -> isize;

/// The library and the shared block it works with, set up once for all
/// tests of this file.
struct Host {
    get_class_object: GetClassObject,
    can_unload_now: CanUnloadNow,
    /// The test's own view of the block the library maps.
    block: Block<'static>,
    /// Tests that depend on what the block says take turns.
    turn: Mutex<()>,
}

/// The library as cargo built it: named by `DEINKLANG_APO_DLL`, or the
/// newest one near this test's own file.
fn library() -> PathBuf {
    if let Some(named) = std::env::var_os("DEINKLANG_APO_DLL") {
        return PathBuf::from(named);
    }
    fn search(directory: &std::path::Path, depth: u32, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(directory) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && depth > 0 {
                search(&path, depth - 1, found);
            } else if path.file_name().is_some_and(|name| name == DLL_NAME) {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    let this = std::env::current_exe().unwrap();
    // Cargo puts a package's artefacts two or three directories up from a
    // test, depending on its version.
    for start in this.ancestors().skip(1).take(4) {
        search(start, 3, &mut found);
        if !found.is_empty() {
            break;
        }
    }
    found
        .into_iter()
        .max_by_key(|path| {
            std::fs::metadata(path)
                .and_then(|file| file.modified())
                .ok()
        })
        .expect("the library was not built; set DEINKLANG_APO_DLL to its path")
}

fn chain_settings() -> Settings {
    // Without the noise suppression, which would take the test's steady
    // tone for noise, and with a gain that drives it into the limiter.
    Macros {
        denoise: 0.0,
        ..Macros::default()
    }
    .to_settings(&Calibration {
        input_gain_db: 12.0,
        ..Calibration::default()
    })
}

fn host() -> &'static Host {
    static HOST: OnceLock<Host> = OnceLock::new();
    HOST.get_or_init(|| {
        // A shared block of the test's own, so that an installation on
        // this machine is left alone. The library finds it through the
        // environment when it creates its first object.
        let path =
            std::env::temp_dir().join(format!("deinklang-host-test-{}.bin", std::process::id()));
        let block = mapping::open_or_create(
            &path,
            &Control {
                mode: Mode::Probe,
                original: false,
                settings: chain_settings(),
            },
        )
        .unwrap()
        .keep();
        // SAFETY: nothing else reads the environment at this point: every
        // test comes through here first, one at a time.
        unsafe { std::env::set_var(BLOCK_PATH_VARIABLE, &path) };

        let library = library();
        // SAFETY: loads the library under test and looks up its two
        // exports, whose signatures are those COM prescribes.
        unsafe {
            let module = LoadLibraryW(&HSTRING::from(library.as_path()))
                .unwrap_or_else(|error| panic!("{}: {error}", library.display()));
            let get_class_object = GetProcAddress(module, s!("DllGetClassObject"))
                .expect("DllGetClassObject is not exported");
            let can_unload_now = GetProcAddress(module, s!("DllCanUnloadNow"))
                .expect("DllCanUnloadNow is not exported");
            Host {
                get_class_object: std::mem::transmute::<Export, GetClassObject>(get_class_object),
                can_unload_now: std::mem::transmute::<Export, CanUnloadNow>(can_unload_now),
                block,
                turn: Mutex::new(()),
            }
        }
    })
}

/// The block in the given mode, for one test at a time.
fn in_mode(mode: Mode) -> (Block<'static>, MutexGuard<'static, ()>) {
    let host = host();
    let turn = host
        .turn
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    assert!(host.block.write_control(&Control {
        mode,
        original: false,
        settings: chain_settings(),
    }));
    (host.block, turn)
}

fn factory() -> IClassFactory {
    let mut factory = ptr::null_mut();
    // SAFETY: valid pointers, as COM would pass them.
    unsafe {
        (host().get_class_object)(&CLASS, &IClassFactory::IID, &mut factory)
            .ok()
            .expect("DllGetClassObject");
        IClassFactory::from_raw(factory)
    }
}

/// An object on its own, initialised.
fn object() -> IAudioProcessingObject {
    // SAFETY: plain COM calls on live interfaces.
    unsafe {
        let object: IAudioProcessingObject = factory().CreateInstance(None).unwrap();
        object.Initialize(&[]).unwrap();
        object
    }
}

#[implement(IAudioMediaType)]
struct MediaType(UNCOMPRESSEDAUDIOFORMAT);

impl IAudioMediaType_Impl for MediaType_Impl {
    fn IsCompressedFormat(&self) -> windows_core::Result<BOOL> {
        Ok(false.into())
    }

    fn IsEqual(&self, _other: Ref<IAudioMediaType>) -> windows_core::Result<u32> {
        Ok(0)
    }

    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
        ptr::null_mut()
    }

    fn GetUncompressedAudioFormat(
        &self,
        format: *mut UNCOMPRESSEDAUDIOFORMAT,
    ) -> windows_core::Result<()> {
        // SAFETY: the caller passes a place for the answer.
        unsafe { *format = self.0 };
        Ok(())
    }
}

fn media_type(subtype: GUID, bits: u32, channels: u32, rate: f32) -> IAudioMediaType {
    MediaType(UNCOMPRESSEDAUDIOFORMAT {
        guidFormatType: subtype,
        dwSamplesPerFrame: channels,
        dwBytesPerSampleContainer: bits / 8,
        dwValidBitsPerSample: bits,
        fFramesPerSecond: rate,
        dwChannelMask: 0,
    })
    .into()
}

fn float(channels: u32, rate: f32) -> IAudioMediaType {
    media_type(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, 32, channels, rate)
}

/// Starts a stream with the same format on both sides.
fn lock(object: &IAudioProcessingObject, format: &IAudioMediaType, max_frames: u32) -> HRESULT {
    lock_pair(object, format, format, max_frames)
}

/// Starts a stream that comes in as `input` and leaves as `output`.
fn lock_pair(
    object: &IAudioProcessingObject,
    input: &IAudioMediaType,
    output: &IAudioMediaType,
    max_frames: u32,
) -> HRESULT {
    let descriptor = |format: &IAudioMediaType| APO_CONNECTION_DESCRIPTOR {
        u32MaxFrameCount: max_frames,
        pFormat: std::mem::ManuallyDrop::new(Some(format.clone())),
        ..Default::default()
    };
    let (input, output) = (descriptor(input), descriptor(output));
    let configuration: IAudioProcessingObjectConfiguration = object.cast().unwrap();
    // SAFETY: one live descriptor each for input and output.
    let result = unsafe {
        configuration.LockForProcess(&[ptr::from_ref(&input)], &[ptr::from_ref(&output)])
    };
    drop(std::mem::ManuallyDrop::into_inner(input.pFormat));
    drop(std::mem::ManuallyDrop::into_inner(output.pFormat));
    result.map_or_else(|error| error.code(), |()| S_OK)
}

fn unlock(object: &IAudioProcessingObject) -> HRESULT {
    let configuration: IAudioProcessingObjectConfiguration = object.cast().unwrap();
    // SAFETY: a plain COM call.
    unsafe { configuration.UnlockForProcess() }.map_or_else(|error| error.code(), |()| S_OK)
}

/// Hands one block to the object, from `input` to `output` (the same
/// buffer for both if `output` is `None`), and returns what the object
/// says about the output: frames and flags.
fn process(
    object: &IAudioProcessingObject,
    input: &mut [f32],
    output: Option<&mut [f32]>,
    frames: u32,
    silent: bool,
) -> (u32, u32) {
    let realtime: IAudioProcessingObjectRT = object.cast().unwrap();
    let source = APO_CONNECTION_PROPERTY {
        pBuffer: input.as_mut_ptr() as usize,
        u32ValidFrameCount: frames,
        u32BufferFlags: if silent { BUFFER_SILENT } else { BUFFER_VALID },
        ..Default::default()
    };
    let mut destination = APO_CONNECTION_PROPERTY {
        pBuffer: output.map_or(source.pBuffer, |output| output.as_mut_ptr() as usize),
        ..Default::default()
    };
    let source_pointer = ptr::from_ref(&source);
    let mut destination_pointer = ptr::from_mut(&mut destination);
    // SAFETY: one live connection each, with buffers of `frames` frames.
    unsafe { realtime.APOProcess(1, &source_pointer, 1, &mut destination_pointer) };
    (
        destination.u32ValidFrameCount,
        destination.u32BufferFlags.0 as u32,
    )
}

/// A loud tone on the first channel and something else on the second.
fn stereo_tone(frames: usize) -> Vec<f32> {
    (0..frames)
        .flat_map(|n| {
            let phase = n as f32 * 440.0 * std::f32::consts::TAU / 48_000.0;
            [phase.sin(), 0.123]
        })
        .collect()
}

/// The reference count an interface reports after one `AddRef`, taken
/// back again.
fn count(interface: &impl Interface) -> u32 {
    // SAFETY: a live interface; the reference added is released at once.
    unsafe {
        let raw = interface.as_raw();
        let vtable = &**raw.cast::<*const IUnknown_Vtbl>();
        (vtable.AddRef)(raw);
        (vtable.Release)(raw)
    }
}

#[test]
fn the_library_is_a_com_library_for_our_class_alone() {
    let host = host();
    // SAFETY: calls of the two exports with the arguments COM would pass,
    // and with the ones it would not.
    unsafe {
        assert_eq!((host.can_unload_now)(), S_FALSE);

        let mut out = ptr::dangling_mut();
        let other = GUID::from_u128(1);
        assert_eq!(
            (host.get_class_object)(&other, &IClassFactory::IID, &mut out),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert!(out.is_null());
        assert_eq!(
            (host.get_class_object)(&CLASS, &IAudioProcessingObject::IID, &mut out),
            E_NOINTERFACE,
            "the factory is not the object"
        );
        assert!(out.is_null());
        assert_eq!(
            (host.get_class_object)(ptr::null(), &IClassFactory::IID, &mut out),
            E_POINTER
        );
        assert_eq!(
            (host.get_class_object)(&CLASS, &IClassFactory::IID, ptr::null_mut()),
            E_POINTER
        );
        factory().LockServer(true).unwrap();
    }
}

#[test]
fn an_object_on_its_own_answers_for_every_interface() {
    // SAFETY: plain COM calls on live interfaces.
    unsafe {
        let object: IAudioProcessingObject = factory().CreateInstance(None).unwrap();
        assert_eq!(count(&object), 1);

        let unknown: IUnknown = object.cast().unwrap();
        let realtime: IAudioProcessingObjectRT = object.cast().unwrap();
        let configuration: IAudioProcessingObjectConfiguration = object.cast().unwrap();
        let effects: IAudioSystemEffects = object.cast().unwrap();
        let effects2: IAudioSystemEffects2 = object.cast().unwrap();
        let effects3: IAudioSystemEffects3 = object.cast().unwrap();
        // One count for the whole object, whichever interface is asked.
        assert_eq!(count(&object), 7);
        assert_eq!(count(&realtime), 7);
        assert_eq!(count(&unknown), 7);

        // COM's rule of identity: IUnknown is the same pointer from
        // everywhere.
        let again: IUnknown = effects3.cast().unwrap();
        assert_eq!(again.as_raw(), unknown.as_raw());
        drop(again);

        let mut out = ptr::dangling_mut();
        let foreign = GUID::from_u128(0xDEAD_BEEF);
        assert_eq!(object.query(&foreign, &mut out), E_NOINTERFACE);
        assert!(out.is_null());
        assert_eq!(object.query(ptr::null(), &mut out), E_POINTER);

        drop((realtime, configuration, effects, effects2, effects3));
        assert_eq!(count(&object), 2);
        drop(unknown);
        assert_eq!(count(&object), 1);
    }
}

/// An object that contains another, the way the audio engine wraps an
/// effect: it answers `IUnknown` itself and passes every other question
/// on to the private `IUnknown` of what it contains.
#[repr(C)]
struct Outer {
    vtable: *const IUnknown_Vtbl,
    references: AtomicU32,
    /// How often the outer object was asked for an interface.
    queries: AtomicU32,
    inner: Cell<*mut c_void>,
}

unsafe extern "system" fn outer_query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: `this` is a live `Outer`, the other pointers are COM's.
    unsafe {
        let outer = &*this.cast::<Outer>();
        outer.queries.fetch_add(1, Ordering::Relaxed);
        if *iid == IUnknown::IID {
            outer.references.fetch_add(1, Ordering::Relaxed);
            *out = this;
            return S_OK;
        }
        let inner = outer.inner.get();
        let vtable = &**inner.cast::<*const IUnknown_Vtbl>();
        (vtable.QueryInterface)(inner, iid, out)
    }
}

unsafe extern "system" fn outer_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `Outer`.
    unsafe {
        (*this.cast::<Outer>())
            .references
            .fetch_add(1, Ordering::Relaxed)
            + 1
    }
}

unsafe extern "system" fn outer_release(this: *mut c_void) -> u32 {
    // The test owns the outer object and frees it itself.
    // SAFETY: `this` is a live `Outer`.
    unsafe {
        (*this.cast::<Outer>())
            .references
            .fetch_sub(1, Ordering::Relaxed)
            - 1
    }
}

static OUTER: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: outer_query,
    AddRef: outer_add_ref,
    Release: outer_release,
};

#[test]
fn an_object_inside_another_lets_the_outer_one_speak_for_it() {
    let (block, _turn) = in_mode(Mode::Probe);
    let before = block.status();
    let outer = Outer {
        vtable: &OUTER,
        references: AtomicU32::new(1),
        queries: AtomicU32::new(0),
        inner: Cell::new(ptr::null_mut()),
    };
    let outer_pointer = ptr::from_ref(&outer).cast_mut().cast::<c_void>();
    let references = || outer.references.load(Ordering::Relaxed);

    // SAFETY: COM calls on live interfaces; `outer` lives longer than
    // everything it contains.
    unsafe {
        // Borrowed for the calls: no reference of its own.
        let outer_unknown = IUnknown::from_raw_borrowed(&outer_pointer).unwrap();
        let factory = factory();

        // The outer object may only ask for the private IUnknown.
        let refused: windows_core::Result<IAudioProcessingObject> =
            factory.CreateInstance(outer_unknown);
        assert_eq!(refused.unwrap_err().code(), CLASS_E_NOAGGREGATION);

        let inner: IUnknown = factory.CreateInstance(outer_unknown).unwrap();
        outer.inner.set(inner.as_raw());
        // Creating does not count on the outer object, and the private
        // IUnknown counts for itself.
        assert_eq!(references(), 1);
        assert_eq!(count(&inner), 1);
        let after = block.status();
        assert_eq!(
            after.counter(Counter::Aggregated),
            before.counter(Counter::Aggregated) + 1
        );

        // An interface from the private IUnknown is counted on the outer
        // object.
        let object: IAudioProcessingObject = inner.cast().unwrap();
        assert_eq!(references(), 2);
        assert_eq!(count(&inner), 1);
        assert_eq!(
            count(&object),
            2,
            "AddRef and Release go to the outer object"
        );
        assert_eq!(count(&inner), 1);

        // A question to that interface is a question to the outer object,
        // which passes it on. (Getting this wrong recurses until the
        // stack ends, which has taken the audio engine down elsewhere.)
        let queries = outer.queries.load(Ordering::Relaxed);
        let realtime: IAudioProcessingObjectRT = object.cast().unwrap();
        let effects: IAudioSystemEffects3 = realtime.cast().unwrap();
        assert_eq!(outer.queries.load(Ordering::Relaxed), queries + 2);
        assert_eq!(references(), 4);

        // The whole has one identity: the outer object's.
        let identity: IUnknown = effects.cast().unwrap();
        assert_eq!(identity.as_raw(), outer_pointer);
        assert_ne!(identity.as_raw(), inner.as_raw());
        drop(identity);

        // The aggregated object works like any other.
        object.Initialize(&[]).unwrap();
        let format = float(2, 48_000.0);
        assert_eq!(lock(&object, &format, 480), S_OK);
        let mut buffer = vec![0.5_f32; 960];
        process(&object, &mut buffer, None, 480, false);
        assert_eq!(buffer[0], 0.5 * PROBE_GAIN);
        assert_eq!(unlock(&object), S_OK);

        drop((object, realtime, effects));
        assert_eq!(
            references(),
            1,
            "every reference came back to the outer object"
        );
        // The outer object lets go of what it contains: the last
        // reference to the private IUnknown.
        let raw = inner.into_raw();
        let vtable = &**raw.cast::<*const IUnknown_Vtbl>();
        assert_eq!((vtable.Release)(raw), 0);
    }
}

#[test]
fn the_object_describes_itself_as_the_setup_registers_it() {
    let object = object();
    // SAFETY: the properties are ours to read and to free.
    unsafe {
        let properties = object.GetRegistrationProperties().unwrap();
        let read = properties.read();
        CoTaskMemFree(Some(properties.cast()));

        assert_eq!(read.clsid, CLASS);
        assert_eq!(read.Flags.0 as u32, APO_FLAGS);
        let text = |units: &[u16]| {
            let end = units.iter().position(|&unit| unit == 0).unwrap();
            String::from_utf16(&units[..end]).unwrap()
        };
        assert_eq!(text(&read.szFriendlyName), FRIENDLY_NAME);
        assert_eq!(text(&read.szCopyrightInfo), COPYRIGHT);
        assert_eq!((read.u32MajorVersion, read.u32MinorVersion), (1, 0));
        assert_eq!(
            (
                read.u32MinInputConnections,
                read.u32MaxInputConnections,
                read.u32MinOutputConnections,
                read.u32MaxOutputConnections
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(read.u32MaxInstances, u32::MAX);
        assert_eq!(read.u32NumAPOInterfaces, 1);
        assert_eq!(read.iidAPOInterfaceList[0], IAudioProcessingObject::IID);
        // The identifier the setup writes as `APOInterface0`.
        assert_eq!(
            IAudioProcessingObject::IID,
            GUID::from_u128(IID_AUDIO_PROCESSING_OBJECT)
        );
    }
}

#[test]
fn float_audio_is_accepted_and_everything_else_refused() {
    let (block, _turn) = in_mode(Mode::Probe);
    let object = object();
    let refused_before = block.status().counter(Counter::Rejected);
    // SAFETY: plain COM calls on live interfaces.
    unsafe {
        for (channels, rate) in [(1, 48_000.0), (2, 48_000.0), (2, 44_100.0), (8, 96_000.0)] {
            let format = float(channels, rate);
            for accepted in [
                object.IsInputFormatSupported(None, &format).unwrap(),
                object.IsOutputFormatSupported(None, &format).unwrap(),
                object.IsInputFormatSupported(&format, &format).unwrap(),
            ] {
                // The format that was asked for, with a reference more.
                assert_eq!(accepted.as_raw(), format.as_raw());
            }
            assert_eq!(count(&format), 1, "the references were given back");
        }

        let stereo = float(2, 48_000.0);
        // A shape the object cannot take in any sample format: no
        // suggestion, and the place for one is left as it was.
        for refused in [float(0, 48_000.0), float(2, 1_000.0)] {
            for asked in [
                object.vtable().IsInputFormatSupported,
                object.vtable().IsOutputFormatSupported,
            ] {
                let mut suggested = ptr::dangling_mut();
                let answer = asked(
                    object.as_raw(),
                    ptr::null_mut(),
                    refused.as_raw(),
                    &mut suggested,
                );
                assert_eq!(answer, APOERR_FORMAT_NOT_SUPPORTED);
                assert_eq!(suggested, ptr::dangling_mut());
            }
        }
        // The object does not convert: both sides have one shape. Asked
        // for another, it suggests the one of its other side.
        for other_side in [float(1, 48_000.0), float(2, 44_100.0)] {
            let mut suggested = ptr::null_mut();
            let answer = (object.vtable().IsInputFormatSupported)(
                object.as_raw(),
                other_side.as_raw(),
                stereo.as_raw(),
                &mut suggested,
            );
            assert_eq!(answer, S_FALSE);
            assert_eq!(suggested, other_side.as_raw());
            drop(IAudioMediaType::from_raw(suggested));
            assert_eq!(count(&other_side), 1);
        }
        // An other side it cannot work with leaves nothing to say yes to,
        // whatever is asked: a stream with that pair does not start.
        let integers = media_type(PCM, 16, 2, 48_000.0);
        for requested in [&integers, &stereo] {
            let input = object.IsInputFormatSupported(&integers, requested);
            assert_eq!(input.unwrap_err().code(), APOERR_FORMAT_NOT_SUPPORTED);
            let output = object.IsOutputFormatSupported(&integers, requested);
            assert_eq!(output.unwrap_err().code(), APOERR_FORMAT_NOT_SUPPORTED);
        }
        assert_eq!(
            lock_pair(&object, &integers, &stereo, 480),
            APOERR_INVALID_CONNECTION_FORMAT
        );
        assert_eq!(
            lock_pair(&object, &stereo, &integers, 480),
            APOERR_INVALID_CONNECTION_FORMAT
        );

        let nothing = object.IsInputFormatSupported(None, None);
        assert_eq!(nothing.unwrap_err().code(), E_POINTER);
        let mut untouched = ptr::dangling_mut();
        let no_request = (object.vtable().IsInputFormatSupported)(
            object.as_raw(),
            stereo.as_raw(),
            ptr::null_mut(),
            &mut untouched,
        );
        assert_eq!(no_request, E_POINTER);
        assert_eq!(untouched, ptr::dangling_mut());
        let nowhere = (object.vtable().IsInputFormatSupported)(
            object.as_raw(),
            ptr::null_mut(),
            stereo.as_raw(),
            ptr::null_mut(),
        );
        assert_eq!(nowhere, E_POINTER);
    }
    assert_eq!(
        block.status().counter(Counter::Rejected),
        refused_before + 10,
        "every answer but yes is counted"
    );
}

#[test]
fn audio_in_another_sample_format_is_answered_with_float_in_the_same_shape() {
    let (_block, _turn) = in_mode(Mode::Probe);
    let object = object();
    // SAFETY: plain COM calls on live interfaces.
    unsafe {
        for (subtype, bits, channels, rate, mask) in [
            (PCM, 16, 2, 48_000.0, 0x3),
            (PCM, 24, 1, 44_100.0, 0x4),
            (PCM, 32, 6, 96_000.0, 0x3F),
            (KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, 64, 2, 48_000.0, 0),
        ] {
            let asked: IAudioMediaType = MediaType(UNCOMPRESSEDAUDIOFORMAT {
                guidFormatType: subtype,
                dwSamplesPerFrame: channels,
                dwBytesPerSampleContainer: bits / 8,
                dwValidBitsPerSample: bits,
                fFramesPerSecond: rate,
                dwChannelMask: mask,
            })
            .into();
            let mut suggested = ptr::null_mut();
            let answer = (object.vtable().IsInputFormatSupported)(
                object.as_raw(),
                ptr::null_mut(),
                asked.as_raw(),
                &mut suggested,
            );
            assert_eq!(answer, S_FALSE, "{bits} bits");
            assert_ne!(suggested, asked.as_raw());
            let suggested = IAudioMediaType::from_raw(suggested);
            assert_eq!(count(&suggested), 1, "the caller holds the only reference");
            assert_eq!(count(&asked), 1);

            // 32-bit float, everything else as asked.
            let expected = UNCOMPRESSEDAUDIOFORMAT {
                guidFormatType: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
                dwSamplesPerFrame: channels,
                dwBytesPerSampleContainer: 4,
                dwValidBitsPerSample: 32,
                fFramesPerSecond: rate,
                dwChannelMask: mask,
            };
            let mut format = UNCOMPRESSEDAUDIOFORMAT::default();
            suggested.GetUncompressedAudioFormat(&mut format).unwrap();
            assert_eq!(format, expected);
            assert!(!suggested.IsCompressedFormat().unwrap().as_bool());

            // The same in the older description, read byte by byte: it is
            // packed, 18 bytes of basic fields and 22 that follow.
            let wave = suggested.GetAudioFormat().cast::<u8>().cast_const();
            let bytes = std::slice::from_raw_parts(wave, 40);
            let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
            let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            assert_eq!(u16_at(0), 0xFFFE, "WAVE_FORMAT_EXTENSIBLE");
            assert_eq!(u32::from(u16_at(2)), channels);
            assert_eq!(u32_at(4), rate as u32);
            assert_eq!(u32_at(8), rate as u32 * channels * 4, "bytes a second");
            assert_eq!(u32::from(u16_at(12)), channels * 4, "bytes a frame");
            assert_eq!(u16_at(14), 32, "bits in a sample's container");
            assert_eq!(u16_at(16), 22, "bytes that follow");
            assert_eq!(u16_at(18), 32, "valid bits");
            assert_eq!(u32_at(20), mask);
            // 00000003-0000-0010-8000-00AA00389B71 the way a GUID lies in
            // memory.
            assert_eq!(
                bytes[24..40],
                [
                    3, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71
                ]
            );

            // It compares itself with others.
            let both = 0x2 | 0x4;
            assert_eq!(suggested.IsEqual(&suggested).unwrap(), both);
            assert_eq!(
                suggested.IsEqual(&float(channels, rate)).unwrap(),
                if mask == 0 { both } else { 0x2 },
                "the same but for the places of the channels"
            );
            assert_eq!(
                suggested.IsEqual(&asked).unwrap(),
                if bits == 64 { 0x2 } else { 0 }
            );
            assert!(suggested.IsEqual(None).is_err());
            assert_eq!(
                suggested
                    .GetUncompressedAudioFormat(ptr::null_mut())
                    .unwrap_err()
                    .code(),
                E_POINTER
            );

            // What the object suggests it also takes: asked again with
            // it, on either side, and as the format of a stream.
            for accepted in [
                object.IsInputFormatSupported(None, &suggested).unwrap(),
                object
                    .IsOutputFormatSupported(&suggested, &suggested)
                    .unwrap(),
            ] {
                assert_eq!(accepted.as_raw(), suggested.as_raw());
            }
            assert_eq!(lock(&object, &suggested, 480), S_OK);
            assert_eq!(object.GetInputChannelCount().unwrap(), channels);
            assert_eq!(unlock(&object), S_OK);
            assert_eq!(count(&suggested), 1);
        }
    }
}

#[test]
fn a_stream_is_only_served_in_the_order_the_engine_keeps() {
    let (_block, _turn) = in_mode(Mode::Probe);
    // SAFETY: plain COM calls on live interfaces.
    unsafe {
        let object: IAudioProcessingObject = factory().CreateInstance(None).unwrap();
        let format = float(2, 48_000.0);
        assert_eq!(lock(&object, &format, 480), APOERR_NOT_INITIALIZED);
        assert_eq!(unlock(&object), APOERR_ALREADY_UNLOCKED);
        assert_eq!(
            object.GetInputChannelCount().unwrap_err().code(),
            APOERR_NOT_INITIALIZED
        );
        // Audio outside a stream is not touched.
        let mut buffer = vec![0.5_f32; 960];
        process(&object, &mut buffer, None, 480, false);
        assert_eq!(buffer, vec![0.5; 960]);

        object.Initialize(&[]).unwrap();
        assert_eq!(
            object.Initialize(&[]).unwrap_err().code(),
            APOERR_ALREADY_INITIALIZED
        );
        object.Reset().unwrap();

        // What the engine must not ask for.
        let configuration: IAudioProcessingObjectConfiguration = object.cast().unwrap();
        assert_eq!(
            configuration.LockForProcess(&[], &[]).unwrap_err().code(),
            APOERR_NUM_CONNECTIONS_INVALID
        );
        assert_eq!(
            lock(&object, &media_type(PCM, 16, 2, 48_000.0), 480),
            APOERR_INVALID_CONNECTION_FORMAT
        );

        assert_eq!(lock(&object, &format, 480), S_OK);
        assert_eq!(lock(&object, &format, 480), APOERR_APO_LOCKED);
        assert_eq!(
            object.Initialize(&[]).unwrap_err().code(),
            APOERR_APO_LOCKED
        );
        assert_eq!(object.GetInputChannelCount().unwrap(), 2);
        assert_eq!(unlock(&object), S_OK);
        assert_eq!(unlock(&object), APOERR_ALREADY_UNLOCKED);

        // And again, with another format.
        assert_eq!(lock(&object, &float(1, 44_100.0), 441), S_OK);
        assert_eq!(object.GetInputChannelCount().unwrap(), 1);
        assert_eq!(unlock(&object), S_OK);
    }
}

#[test]
fn probe_mode_turns_the_microphone_down_by_exactly_twelve_decibels() {
    let (block, _turn) = in_mode(Mode::Probe);
    let before = block.status();
    let object = object();
    assert_eq!(lock(&object, &float(2, 48_000.0), 480), S_OK);

    let input = stereo_tone(480);
    // In place, as the engine usually works.
    let mut buffer = input.clone();
    assert_eq!(
        process(&object, &mut buffer, None, 480, false),
        (480, BUFFER_VALID.0 as u32)
    );
    for (out, original) in buffer.iter().zip(&input) {
        assert_eq!(*out, original * PROBE_GAIN);
    }

    // From one buffer into another: the input stays as it was.
    let mut source = input.clone();
    let mut destination = vec![9.0_f32; 960];
    process(&object, &mut source, Some(&mut destination), 480, false);
    assert_eq!(source, input);
    assert_eq!(destination, buffer);

    // Fewer frames than the buffer holds: the rest is not touched.
    let mut short = input.clone();
    assert_eq!(process(&object, &mut short, None, 100, false).0, 100);
    assert_eq!(short[..200], buffer[..200]);
    assert_eq!(short[200..], input[200..]);

    // A buffer flagged silent may hold anything and counts as zeros.
    let mut garbage = vec![7.0_f32; 960];
    assert_eq!(
        process(&object, &mut garbage, None, 480, true),
        (480, BUFFER_SILENT.0 as u32)
    );
    assert!(garbage.iter().all(|&sample| sample == 0.0));

    // SAFETY: plain COM calls on live interfaces.
    unsafe {
        assert_eq!(object.GetLatency().unwrap(), 0);
        let realtime: IAudioProcessingObjectRT = object.cast().unwrap();
        assert_eq!(realtime.CalcInputFrames(123), 123);
        assert_eq!(realtime.CalcOutputFrames(456), 456);
    }
    assert_eq!(unlock(&object), S_OK);

    // The proof of life the setup looks for.
    let after = block.status();
    assert_eq!(after.calls_since(&before), 4);
    assert_eq!(after.state, State::Probe);
    assert_eq!(after.process, std::process::id());
    assert_eq!(
        (after.rate, after.channels, after.max_frames),
        (48_000, 2, 480)
    );
    assert_eq!(
        after.counter(Counter::Locked),
        before.counter(Counter::Locked) + 1
    );
    assert_eq!(
        after.counter(Counter::Unlocked),
        before.counter(Counter::Unlocked) + 1
    );
    assert!(after.counter(Counter::Created) > before.counter(Counter::Created));
    assert!(after.counter(Counter::Initialized) > before.counter(Counter::Initialized));
}

#[test]
fn chain_mode_runs_the_voice_chain_and_keeps_a_loud_tone_under_the_ceiling() {
    let (block, _turn) = in_mode(Mode::Chain);
    let ceiling = deinklang_dsp::util::db_to_lin(chain_settings().limiter.ceiling_db);
    let object = object();
    assert_eq!(lock(&object, &float(2, 48_000.0), 480), S_OK);
    // The limiter looks ahead; the noise suppression is off.
    // SAFETY: a plain COM call.
    assert_eq!(unsafe { object.GetLatency() }.unwrap(), 24_791);

    let input = stereo_tone(48_000);
    let mut buffer = input.clone();
    for chunk in buffer.chunks_mut(960) {
        assert_eq!(
            process(&object, chunk, None, 480, false),
            (480, BUFFER_VALID.0 as u32)
        );
    }
    assert_ne!(buffer, input);
    assert!(buffer.chunks(2).all(|frame| frame[0] == frame[1]));
    let peak = buffer.iter().fold(0.0_f32, |peak, x| peak.max(x.abs()));
    assert!(peak <= ceiling, "{peak} > {ceiling}");
    assert!(peak > ceiling / 2.0, "{peak}");
    assert_eq!(block.status().state, State::Chain);
    assert!(block.take_levels().limiter_db > 0.0);

    // Silence still lets out what the chain holds back, so it is not
    // passed on as silence.
    let mut silence = vec![7.0_f32; 960];
    assert_eq!(
        process(&object, &mut silence, None, 480, true),
        (480, BUFFER_VALID.0 as u32)
    );
    assert!(silence.iter().any(|&sample| sample != 0.0));
    assert_eq!(unlock(&object), S_OK);

    // At 44.1 kHz, which a microphone is as likely to run at, the chain
    // runs as well. The limiter looks 109 samples ahead there.
    assert_eq!(lock(&object, &float(2, 44_100.0), 441), S_OK);
    // SAFETY: a plain COM call.
    assert_eq!(unsafe { object.GetLatency() }.unwrap(), 24_716);
    let mut processed = input[..882].to_vec();
    process(&object, &mut processed, None, 441, false);
    assert_ne!(processed, input[..882]);
    assert!(processed.chunks(2).all(|frame| frame[0] == frame[1]));
    assert_eq!(block.status().state, State::Chain);
    assert_eq!(unlock(&object), S_OK);

    // At a rate the chain does not work at it does not run, and the block
    // says so.
    assert_eq!(lock(&object, &float(2, 50_000.0), 500), S_OK);
    let mut untouched = input[..1_000].to_vec();
    process(&object, &mut untouched, None, 500, false);
    assert_eq!(untouched, input[..1_000]);
    assert_eq!(block.status().state, State::WrongRate);
    // SAFETY: a plain COM call.
    assert_eq!(unsafe { object.GetLatency() }.unwrap(), 0);
    assert_eq!(unlock(&object), S_OK);
}

#[test]
fn new_settings_reach_a_running_stream() {
    let (block, _turn) = in_mode(Mode::Bypass);
    let object = object();
    assert_eq!(lock(&object, &float(1, 48_000.0), 480), S_OK);
    let mut buffer = vec![0.5_f32; 480];
    process(&object, &mut buffer, None, 480, false);
    assert_eq!(buffer, vec![0.5; 480]);
    assert_eq!(block.status().state, State::Bypassed);

    assert!(block.write_control(&Control {
        mode: Mode::Probe,
        original: false,
        settings: chain_settings(),
    }));
    process(&object, &mut buffer, None, 480, false);
    assert_eq!(buffer, vec![0.5 * PROBE_GAIN; 480]);
    assert_eq!(unlock(&object), S_OK);
}

/// The microphone falls silent while the stream fades from the chain to the
/// untouched audio. What the chain still lets out must not be handed on as
/// silence, which the engine would not play.
#[test]
fn the_end_of_the_chain_is_handed_on_when_the_microphone_falls_silent() {
    let (block, _turn) = in_mode(Mode::Chain);
    let object = object();
    assert_eq!(lock(&object, &float(2, 48_000.0), 480), S_OK);
    for chunk in stereo_tone(4_800).chunks_mut(960) {
        process(&object, chunk, None, 480, false);
    }
    assert!(block.write_control(&Control {
        mode: Mode::Bypass,
        original: false,
        settings: chain_settings(),
    }));
    // The fade takes two of these blocks. The limiter holds back 119 samples.
    let mut buffer = vec![7.0_f32; 960];
    assert_eq!(
        process(&object, &mut buffer, None, 480, true),
        (480, BUFFER_VALID.0 as u32)
    );
    assert!(buffer.iter().any(|&sample| sample.abs() > 0.1));
    assert_eq!(block.status().state, State::Chain);
    for _ in 0..3 {
        process(&object, &mut buffer, None, 480, true);
    }
    assert_eq!(
        process(&object, &mut buffer, None, 480, true),
        (480, BUFFER_SILENT.0 as u32)
    );
    assert!(buffer.iter().all(|&sample| sample == 0.0));
    assert_eq!(block.status().state, State::Bypassed);
    assert_eq!(unlock(&object), S_OK);
}

#[test]
fn every_object_has_an_entry_and_one_of_them_hands_out_what_it_measures() {
    let (block, _turn) = in_mode(Mode::Bypass);
    let before = block.status();
    let mut reader = FrameReader::new(block);
    let format = float(2, 48_000.0);
    let objects = [object(), object()];
    for object in &objects {
        assert_eq!(lock(object, &format, 480), S_OK);
    }
    let input = stereo_tone(480);
    for _ in 0..100 {
        for object in &objects {
            let mut buffer = input.clone();
            process(object, &mut buffer, None, 480, false);
            assert_eq!(buffer, input);
        }
    }
    let status = block.status();
    let running: Vec<_> = status.running_since(&before).collect();
    assert_eq!(running.len(), 2);
    for entry in running {
        assert_eq!((entry.process, entry.rate), (std::process::id(), 48_000));
        assert_eq!(entry.state, State::Bypassed);
    }
    // A second of audio from one of them, at 50 a second.
    let mut frames = Vec::new();
    reader.read(block, &mut frames);
    assert_eq!(frames.len(), 50);
    assert!(frames.iter().all(|frame| frame.peak > 0.99), "{frames:?}");
    for object in &objects {
        assert_eq!(unlock(object), S_OK);
    }
    assert_eq!(block.status().entries.iter().flatten().count(), 0);
}

#[test]
fn no_effects_are_announced_for_switching() {
    let object = object();
    // SAFETY: plain COM calls with places for the answers.
    unsafe {
        let effects2: IAudioSystemEffects2 = object.cast().unwrap();
        let mut list = ptr::dangling_mut::<GUID>();
        let mut number = 7;
        effects2
            .GetEffectsList(&mut list, &mut number, HANDLE::default())
            .unwrap();
        assert!(list.is_null());
        assert_eq!(number, 0);
        assert_eq!(
            effects2
                .GetEffectsList(ptr::null_mut(), &mut number, HANDLE::default())
                .unwrap_err()
                .code(),
            E_POINTER
        );

        let effects3: IAudioSystemEffects3 = object.cast().unwrap();
        let mut list = ptr::dangling_mut::<AUDIO_SYSTEMEFFECT>();
        let mut number = 7;
        effects3
            .GetControllableSystemEffectsList(&mut list, &mut number, None)
            .unwrap();
        assert!(list.is_null());
        assert_eq!(number, 0);
        assert_eq!(
            effects3
                .GetControllableSystemEffectsList(&mut list, ptr::null_mut(), None)
                .unwrap_err()
                .code(),
            E_POINTER
        );
        let switched = effects3.SetAudioSystemEffectState(CLASS, AUDIO_SYSTEMEFFECT_STATE_ON);
        assert_eq!(switched.unwrap_err().code(), ERROR_NOT_FOUND.to_hresult());
    }
}

// The object once more, without the `windows` crate's idea of the
// interfaces: every identifier, every position in a vtable and every
// structure below is written out from Microsoft's headers, so that a
// mistake in the crate's definitions (which both the library and the tests
// above are built from) would show here.

/// `IAudioProcessingObject` and its methods' positions after the three of
/// `IUnknown` (`audioenginebaseapo.h`: Reset, GetLatency,
/// GetRegistrationProperties, Initialize, IsInputFormatSupported,
/// IsOutputFormatSupported, GetInputChannelCount).
const IID_APO: GUID = GUID::from_u128(0xFD7F2B29_24D0_4B5C_B177_592C39F9CA10);
const RESET: usize = 3;
const GET_LATENCY: usize = 4;
const GET_REGISTRATION_PROPERTIES: usize = 5;
const INITIALIZE: usize = 6;
const IS_INPUT_FORMAT_SUPPORTED: usize = 7;
const IS_OUTPUT_FORMAT_SUPPORTED: usize = 8;
const GET_INPUT_CHANNEL_COUNT: usize = 9;

/// `IAudioProcessingObjectRT` (`audioenginebaseapo.h`: APOProcess,
/// CalcInputFrames, CalcOutputFrames).
const IID_REALTIME: GUID = GUID::from_u128(0x9E1D6A6D_DDBC_4E95_A4C7_AD64BA37846C);
const APO_PROCESS: usize = 3;
const CALC_INPUT_FRAMES: usize = 4;
const CALC_OUTPUT_FRAMES: usize = 5;

/// `IAudioProcessingObjectConfiguration` (`audioenginebaseapo.h`:
/// LockForProcess, UnlockForProcess).
const IID_CONFIGURATION: GUID = GUID::from_u128(0x0E5ED805_ABA6_49C3_8F9A_2B8C889C4FA8);
const LOCK_FOR_PROCESS: usize = 3;
const UNLOCK_FOR_PROCESS: usize = 4;

/// `IAudioSystemEffects` (no methods), `IAudioSystemEffects2`
/// (GetEffectsList; both `audioenginebaseapo.h`) and `IAudioSystemEffects3`
/// (GetControllableSystemEffectsList, SetAudioSystemEffectState;
/// `audioengineextensionapo.h`).
const IID_EFFECTS: GUID = GUID::from_u128(0x5FA00F27_ADD6_499A_8A9D_6B98521FA75B);
const IID_EFFECTS_2: GUID = GUID::from_u128(0xBAFE99D2_7436_44CE_9E0E_4D89AFBFFF56);
const IID_EFFECTS_3: GUID = GUID::from_u128(0xC58B31CD_FC6A_4255_BC1F_AD29BB0A4A17);
const GET_EFFECTS_LIST: usize = 3;
const GET_CONTROLLABLE_EFFECTS_LIST: usize = 4;
const SET_EFFECT_STATE: usize = 5;

/// `IAudioMediaType` (`audiomediatype.h`: IsCompressedFormat, IsEqual,
/// GetAudioFormat, GetUncompressedAudioFormat).
const IID_MEDIA_TYPE: GUID = GUID::from_u128(0x4E997F73_B71F_4798_873B_ED7DFCF15B4D);

/// `IUnknown` (`unknwn.h`: QueryInterface, AddRef, Release).
const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);
const QUERY_INTERFACE: usize = 0;
const RELEASE: usize = 2;

/// `UNCOMPRESSEDAUDIOFORMAT` (`audiomediatype.h`).
#[repr(C)]
struct PlainFormat {
    kind: GUID,
    samples_per_frame: u32,
    bytes_per_sample_container: u32,
    valid_bits_per_sample: u32,
    frames_per_second: f32,
    channel_mask: u32,
}

/// `APO_CONNECTION_DESCRIPTOR` (`audioenginebaseapo.h`).
#[repr(C)]
struct PlainDescriptor {
    kind: i32,
    buffer: usize,
    max_frame_count: u32,
    format: *mut c_void,
    signature: u32,
}

/// `APO_CONNECTION_PROPERTY` (`audioapotypes.h`), with `BUFFER_VALID` = 1.
#[repr(C)]
struct PlainProperty {
    buffer: usize,
    valid_frame_count: u32,
    buffer_flags: i32,
    signature: u32,
}

/// A media type with a vtable written by hand, in the header's order.
#[repr(C)]
struct PlainMediaType {
    vtable: *const PlainMediaTypeVtable,
    references: AtomicU32,
    format: PlainFormat,
}

#[repr(C)]
struct PlainMediaTypeVtable {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    is_compressed_format: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    is_equal: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut u32) -> HRESULT,
    get_audio_format: unsafe extern "system" fn(*mut c_void) -> *const c_void,
    get_uncompressed_audio_format:
        unsafe extern "system" fn(*mut c_void, *mut PlainFormat) -> HRESULT,
}

unsafe extern "system" fn plain_query_interface(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: `this` is a live `PlainMediaType`, the other pointers are
    // the caller's.
    unsafe {
        if *iid != IID_UNKNOWN && *iid != IID_MEDIA_TYPE {
            *out = ptr::null_mut();
            return E_NOINTERFACE;
        }
        plain_add_ref(this);
        *out = this;
    }
    S_OK
}

unsafe extern "system" fn plain_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live `PlainMediaType`.
    let media_type = unsafe { &*this.cast::<PlainMediaType>() };
    media_type.references.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn plain_release(this: *mut c_void) -> u32 {
    // The test owns the media type and frees it itself.
    // SAFETY: `this` is a live `PlainMediaType`.
    let media_type = unsafe { &*this.cast::<PlainMediaType>() };
    media_type.references.fetch_sub(1, Ordering::Relaxed) - 1
}

unsafe extern "system" fn plain_is_compressed_format(
    _this: *mut c_void,
    compressed: *mut i32,
) -> HRESULT {
    // SAFETY: the caller passes a place for the answer.
    unsafe { *compressed = 0 };
    S_OK
}

unsafe extern "system" fn plain_is_equal(
    _this: *mut c_void,
    _other: *mut c_void,
    flags: *mut u32,
) -> HRESULT {
    // SAFETY: the caller passes a place for the answer.
    unsafe { *flags = 0 };
    S_OK
}

unsafe extern "system" fn plain_get_audio_format(_this: *mut c_void) -> *const c_void {
    ptr::null()
}

unsafe extern "system" fn plain_get_uncompressed_audio_format(
    this: *mut c_void,
    format: *mut PlainFormat,
) -> HRESULT {
    // SAFETY: `this` is a live `PlainMediaType`, and the caller passes a
    // place for the answer.
    unsafe {
        format.write(ptr::read(
            &raw const (*this.cast::<PlainMediaType>()).format,
        ))
    };
    S_OK
}

static PLAIN_MEDIA_TYPE: PlainMediaTypeVtable = PlainMediaTypeVtable {
    query_interface: plain_query_interface,
    add_ref: plain_add_ref,
    release: plain_release,
    is_compressed_format: plain_is_compressed_format,
    is_equal: plain_is_equal,
    get_audio_format: plain_get_audio_format,
    get_uncompressed_audio_format: plain_get_uncompressed_audio_format,
};

/// The function at position `index` of the vtable behind an interface
/// pointer.
///
/// # Safety
///
/// `interface` must be a live interface pointer whose vtable has a
/// function of type `F` at that position.
unsafe fn slot<F: Copy>(interface: *mut c_void, index: usize) -> F {
    assert_eq!(size_of::<F>(), size_of::<*const c_void>());
    // SAFETY: an interface pointer points to a pointer to a row of
    // function pointers; the rest is the caller's promise.
    unsafe {
        let vtable = *interface.cast::<*const *const c_void>();
        std::mem::transmute_copy(&*vtable.add(index))
    }
}

/// `QueryInterface` by position; panics if the interface is refused.
///
/// # Safety
///
/// `interface` must be a live interface pointer.
unsafe fn query(interface: *mut c_void, iid: &GUID) -> *mut c_void {
    type Query = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
    let mut out = ptr::null_mut();
    // SAFETY: every interface begins with `QueryInterface`.
    let answer = unsafe { slot::<Query>(interface, QUERY_INTERFACE)(interface, iid, &mut out) };
    assert_eq!(answer, S_OK, "{iid:?}");
    assert!(!out.is_null());
    out
}

/// `Release` by position.
///
/// # Safety
///
/// `interface` must be a live interface pointer the caller holds a
/// reference to.
unsafe fn release(interface: *mut c_void) -> u32 {
    type Release = unsafe extern "system" fn(*mut c_void) -> u32;
    // SAFETY: every interface has `Release` third.
    unsafe { slot::<Release>(interface, RELEASE)(interface) }
}

#[test]
fn the_object_is_laid_out_as_microsoft_s_headers_say() {
    type Plain = unsafe extern "system" fn(*mut c_void) -> HRESULT;
    type Latency = unsafe extern "system" fn(*mut c_void, *mut i64) -> HRESULT;
    type Properties = unsafe extern "system" fn(*mut c_void, *mut *mut u8) -> HRESULT;
    type Initialize = unsafe extern "system" fn(*mut c_void, u32, *const u8) -> HRESULT;
    type FormatSupported = unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *mut *mut c_void,
    ) -> HRESULT;
    type ChannelCount = unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT;
    type Lock = unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const *const PlainDescriptor,
        u32,
        *const *const PlainDescriptor,
    ) -> HRESULT;
    type Process = unsafe extern "system" fn(
        *mut c_void,
        u32,
        *const *const PlainProperty,
        u32,
        *mut *mut PlainProperty,
    );
    type Frames = unsafe extern "system" fn(*mut c_void, u32) -> u32;
    type EffectsList =
        unsafe extern "system" fn(*mut c_void, *mut *mut GUID, *mut u32, *mut c_void) -> HRESULT;
    type ControllableList =
        unsafe extern "system" fn(*mut c_void, *mut *mut u8, *mut u32, *mut c_void) -> HRESULT;
    type SetState = unsafe extern "system" fn(*mut c_void, GUID, i32) -> HRESULT;

    let (_block, _turn) = in_mode(Mode::Probe);
    let media_type = PlainMediaType {
        vtable: &PLAIN_MEDIA_TYPE,
        references: AtomicU32::new(1),
        format: PlainFormat {
            // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT (`ksmedia.h`).
            kind: GUID::from_u128(0x00000003_0000_0010_8000_00AA00389B71),
            samples_per_frame: 2,
            bytes_per_sample_container: 4,
            valid_bits_per_sample: 32,
            frames_per_second: 48_000.0,
            channel_mask: 0x3,
        },
    };
    let format = ptr::from_ref(&media_type).cast_mut().cast::<c_void>();

    // SAFETY: every call goes to the position the header gives the method,
    // with the arguments the header gives it.
    unsafe {
        let unknown: IUnknown = factory().CreateInstance(None).unwrap();
        let unknown = unknown.into_raw();
        let apo = query(unknown, &IID_APO);
        let realtime = query(unknown, &IID_REALTIME);
        let configuration = query(unknown, &IID_CONFIGURATION);
        let effects = query(unknown, &IID_EFFECTS);
        let effects2 = query(unknown, &IID_EFFECTS_2);
        let effects3 = query(unknown, &IID_EFFECTS_3);

        assert_eq!(
            slot::<Initialize>(apo, INITIALIZE)(apo, 0, ptr::null()),
            S_OK
        );
        assert_eq!(slot::<Plain>(apo, RESET)(apo), S_OK);
        let mut latency = -1;
        assert_eq!(slot::<Latency>(apo, GET_LATENCY)(apo, &mut latency), S_OK);
        assert_eq!(latency, 0);
        let mut channels = 0;
        // APOERR_NOT_INITIALIZED (`audioenginebaseapo.h`).
        assert_eq!(
            slot::<ChannelCount>(apo, GET_INPUT_CHANNEL_COUNT)(apo, &mut channels).0 as u32,
            0x887D_0002
        );

        // The registration: CLSID first, then the flags, then two names
        // of 256 characters, then eight numbers, then the interface.
        let mut properties = ptr::null_mut();
        let get = slot::<Properties>(apo, GET_REGISTRATION_PROPERTIES);
        assert_eq!(get(apo, &mut properties), S_OK);
        assert_eq!(properties.cast::<GUID>().read_unaligned(), CLASS);
        let number = |at: usize| properties.add(at).cast::<u32>().read_unaligned();
        assert_eq!(number(16), APO_FLAGS);
        let numbers = 20 + 2 * 256 * 2;
        assert_eq!(number(numbers), 1, "major version");
        assert_eq!(number(numbers + 4 * 6), u32::MAX, "instances");
        assert_eq!(number(numbers + 4 * 7), 1, "interfaces");
        assert_eq!(
            properties
                .add(numbers + 4 * 8)
                .cast::<GUID>()
                .read_unaligned(),
            IID_APO
        );
        CoTaskMemFree(Some(properties.cast_const().cast()));

        for position in [IS_INPUT_FORMAT_SUPPORTED, IS_OUTPUT_FORMAT_SUPPORTED] {
            let mut supported = ptr::null_mut();
            let asked = slot::<FormatSupported>(apo, position);
            assert_eq!(asked(apo, ptr::null_mut(), format, &mut supported), S_OK);
            assert_eq!(supported, format, "the format that was asked for");
            assert_eq!(media_type.references.load(Ordering::Relaxed), 2);
            assert_eq!(release(supported), 1);
        }

        let descriptor = PlainDescriptor {
            // APO_CONNECTION_BUFFER_TYPE_EXTERNAL.
            kind: 1,
            buffer: 0,
            max_frame_count: 480,
            format,
            signature: 0,
        };
        let descriptor = ptr::from_ref(&descriptor);
        let lock = slot::<Lock>(configuration, LOCK_FOR_PROCESS);
        assert_eq!(lock(configuration, 1, &descriptor, 1, &descriptor), S_OK);
        assert_eq!(
            slot::<ChannelCount>(apo, GET_INPUT_CHANNEL_COUNT)(apo, &mut channels),
            S_OK
        );
        assert_eq!(channels, 2);

        let input = stereo_tone(480);
        let mut buffer = input.clone();
        let source = PlainProperty {
            buffer: buffer.as_mut_ptr() as usize,
            valid_frame_count: 480,
            buffer_flags: 1,
            signature: 0,
        };
        let mut destination = PlainProperty {
            buffer: source.buffer,
            valid_frame_count: 0,
            buffer_flags: 0,
            signature: 0,
        };
        let source = ptr::from_ref(&source);
        let mut destination_pointer = ptr::from_mut(&mut destination);
        slot::<Process>(realtime, APO_PROCESS)(realtime, 1, &source, 1, &mut destination_pointer);
        assert_eq!(
            (destination.valid_frame_count, destination.buffer_flags),
            (480, 1)
        );
        for (out, original) in buffer.iter().zip(&input) {
            assert_eq!(*out, original * PROBE_GAIN);
        }
        assert_eq!(
            slot::<Frames>(realtime, CALC_INPUT_FRAMES)(realtime, 123),
            123
        );
        assert_eq!(
            slot::<Frames>(realtime, CALC_OUTPUT_FRAMES)(realtime, 456),
            456
        );

        assert_eq!(
            slot::<Plain>(configuration, UNLOCK_FOR_PROCESS)(configuration),
            S_OK
        );
        // APOERR_ALREADY_UNLOCKED (`audioenginebaseapo.h`).
        assert_eq!(
            slot::<Plain>(configuration, UNLOCK_FOR_PROCESS)(configuration).0 as u32,
            0x887D_0006
        );
        assert_eq!(media_type.references.load(Ordering::Relaxed), 1);

        let mut list = ptr::dangling_mut();
        let mut number = 7;
        let effects_list = slot::<EffectsList>(effects2, GET_EFFECTS_LIST);
        assert_eq!(
            effects_list(effects2, &mut list, &mut number, ptr::null_mut()),
            S_OK
        );
        assert_eq!((list, number), (ptr::null_mut(), 0));
        // The later interfaces begin with the earlier ones.
        let effects_list = slot::<EffectsList>(effects3, GET_EFFECTS_LIST);
        let mut number = 7;
        assert_eq!(
            effects_list(effects3, &mut list, &mut number, ptr::null_mut()),
            S_OK
        );
        assert_eq!(number, 0);
        let mut controllable = ptr::dangling_mut();
        let mut number = 7;
        let controllable_list = slot::<ControllableList>(effects3, GET_CONTROLLABLE_EFFECTS_LIST);
        assert_eq!(
            controllable_list(effects3, &mut controllable, &mut number, ptr::null_mut()),
            S_OK
        );
        assert_eq!((controllable, number), (ptr::null_mut(), 0));
        // HRESULT_FROM_WIN32(ERROR_NOT_FOUND), with AUDIO_SYSTEMEFFECT_STATE_ON = 1.
        assert_eq!(
            slot::<SetState>(effects3, SET_EFFECT_STATE)(effects3, CLASS, 1).0 as u32,
            0x8007_0490
        );

        // Seven references, one per interface handed out; the last one
        // ends the object.
        for (left, interface) in [effects3, effects2, effects, configuration, realtime, apo]
            .into_iter()
            .enumerate()
        {
            assert_eq!(release(interface), 6 - left as u32);
        }
        assert_eq!(release(unknown), 0);
    }
}
