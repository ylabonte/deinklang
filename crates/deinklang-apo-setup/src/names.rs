//! Where in the registry Windows keeps what the setup reads and writes.
//! All paths are below `HKEY_LOCAL_MACHINE`. Every name says where it
//! comes from.

use deinklang_windows::identity::{CLSID, guid_string};

/// Everything the setup changes is below this key. Windows keeps that part
/// of the registry in one file (a "hive"), which is what gets flushed.
pub const HIVE: &str = "SOFTWARE";

/// The capture endpoints, one key per endpoint named by its GUID in
/// braces. Source: Equalizer APO's developer documentation and every
/// installer read for this (Equalizer APO, EqualizerAPO-XT, Somike).
pub const CAPTURE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";

/// Where an endpoint's effects are registered.
pub fn fx_key(endpoint: &str) -> String {
    format!(r"{CAPTURE}\{endpoint}\FxProperties")
}

/// Where Windows keeps an endpoint's other properties, among them its name
/// and what [`is_format`] knows.
pub fn properties_key(endpoint: &str) -> String {
    format!(r"{CAPTURE}\{endpoint}\Properties")
}

/// The property sets in which Windows keeps formats of an endpoint. Each
/// value is a format (`WAVEFORMATEX`, for some of them the extensible kind)
/// in the envelope Learn describes in "PKEY_AudioEngine_OEMFormat".
///
/// Source: registry dumps of a virtual machine with Windows 11, in which
/// values of these four came and went together: 2, 3, 4, 5, 9 and 10 of the
/// first, 2, 4, 5, 9 and 10 of the second, 0 and 1 of the third and 3 of the
/// last. Which of them there are depends on the effects. Nothing Microsoft
/// publishes was found on these values. So the sets are taken whole, all but
/// the third ([`DERIVED`]), and the values never looked into.
///
/// Not here: `PKEY_AudioEngine_DeviceFormat`
/// (`{f19f064d-082c-4e27-bc73-6882a1bb8e4c},0`), the format the user chose.
/// Windows was not seen to drop it.
///
/// Learn ("Device Properties") asks programs not to set the properties of an
/// endpoint. The setup only gives back what it found there, where it is
/// missing.
const FORMATS: [&str; 3] = [
    "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68}",
    "{33b83365-ab41-4b3b-8f32-ab8d96168070}",
    "{624f56de-fd24-473e-814a-de40aacaed16}",
];

/// The one value of the third set that is a format Windows worked out. Of
/// the others, Microsoft documents 3 (`PKEY_AudioEngine_OEMFormat`) and 6
/// (`PKEY_AudioEngine_OEMPeriod`): a driver brings them in its installation
/// file, and a newer one that does without must not get them back. And 1 is
/// `PERIOD`.
const DERIVED: &str = "{e4870e26-3cc5-4cd2-ba46-ca0a9a70ed04},0";

/// Not one of the formats: a number of eight bytes, 101587 on the machine of
/// the dumps, which fits the length of a block of audio in units of 100 ns.
/// It was there also when all others were gone. It is not what tells Windows
/// which effects the others were made for: it was the same with all of them.
#[cfg(test)]
pub const PERIOD: &str = "{e4870e26-3cc5-4cd2-ba46-ca0a9a70ed04},1";

/// Whether a value of [`properties_key`] is one of those Windows keeps the
/// formats in.
pub fn is_format(name: &str) -> bool {
    let Some((set, id)) = name.split_once(',') else {
        return false;
    };
    if name.eq_ignore_ascii_case(DERIVED) {
        return true;
    }
    let number = (1..=10).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit());
    number && FORMATS.iter().any(|known| known.eq_ignore_ascii_case(set))
}

/// The COM class of the processing object. Source: COM's registration
/// rules; the machine-wide classes are `HKLM\SOFTWARE\Classes\CLSID`.
pub fn class_key() -> String {
    format!(r"SOFTWARE\Classes\CLSID\{}", guid_string(CLSID))
}

/// Below the class: the library that implements it (default value) and its
/// `ThreadingModel`.
pub fn server_key() -> String {
    format!(r"{}\InprocServer32", class_key())
}

/// The registration as an audio processing object: what `RegisterAPO` from
/// the SDK writes. Source: "Implementing Audio Processing Objects" (Learn),
/// section "Registering APOs for Processing Modes and Effects in the INF
/// File"; the same key in Equalizer APO and Somike.
pub fn apo_key() -> String {
    format!(
        r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{}",
        guid_string(CLSID)
    )
}

/// The key of [`SWITCH`].
pub const AUDIO: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio";

/// `REG_DWORD` 1 makes the audio engine run outside its protected
/// environment, which is what lets it load effects Microsoft did not sign.
/// Source: Learn calls it a "test key" in "Implementing Audio Processing
/// Objects"; Equalizer APO's installer (`Setup.nsi`) and EqualizerAPO-XT
/// set it at this place.
pub const SWITCH: &str = "DisableProtectedAudioDG";

/// `PKEY_FX_*`, the effect of each slot as a class identifier (`REG_SZ`).
/// Source: `audioenginebaseapo.h`, format id
/// `D04E05A6-594B-4fb6-A80D-01AF5EED7D1D` with the property ids below.
const FX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}";

/// `PKEY_*_ProcessingModes_Supported_For_Streaming` (`REG_MULTI_SZ`).
/// Source: `audioenginebaseapo.h`, format id
/// `d3993a3f-99c2-4402-b5ec-a92a0367664b`, property ids 5, 6 and 7 for
/// stream, mode and endpoint effect.
const MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b}";

/// `PKEY_AudioEndpoint_Disable_SysFx`: anything but 0 switches the effects
/// of the endpoint off ("audio enhancements"). Windows sets it by itself
/// after ten failures to start an effect. Not every slot obeys: on Windows
/// 11 26H2 the endpoint effect was seen to run all the same, and the other
/// three were not. So it says what was asked for, and only the self-test
/// or the shared block what runs. Source: `mmdeviceapi.h` as the
/// `windows` crate carries it (`1da5d803-d492-4edd-8c23-e0c0ffee7f0e`, 5);
/// the same name in EqualizerAPO-XT (`DeviceAPOInfoKeys.h`) and Somike
/// (`fx_config.h`).
pub const DISABLE_EFFECTS: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";

/// `AUDIO_SIGNALPROCESSINGMODE_DEFAULT`. Source for all modes: `ksmedia.h`
/// as the `windows` crate carries it (`Win32::Media::KernelStreaming`,
/// generated from the SDK); default and communications are also quoted in
/// Learn's "PKEY_MFX_ProcessingModes_Supported_For_Streaming", all of them
/// in EqualizerAPO-XT (`DeviceAPOInfoKeys.h`).
pub const MODE_DEFAULT: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
/// `AUDIO_SIGNALPROCESSINGMODE_COMMUNICATIONS`.
pub const MODE_COMMUNICATIONS: &str = "{98951333-B9CD-48B1-A0A3-FF40682D73F7}";
/// `AUDIO_SIGNALPROCESSINGMODE_SPEECH`.
pub const MODE_SPEECH: &str = "{FC1CFC9B-B9D6-4CFA-B5E0-4BB2166878B2}";

/// Property ids of the format `FX`. Source: `audioenginebaseapo.h`.
pub mod pid {
    /// `PKEY_FX_PreMixEffectClsid` (LFX).
    pub const PRE_MIX: u32 = 1;
    /// `PKEY_FX_PostMixEffectClsid` (GFX).
    pub const POST_MIX: u32 = 2;
    /// `PKEY_FX_StreamEffectClsid` (SFX).
    pub const STREAM: u32 = 5;
    /// `PKEY_FX_ModeEffectClsid` (MFX).
    pub const MODE: u32 = 6;
    /// `PKEY_FX_EndpointEffectClsid` (EFX).
    pub const ENDPOINT: u32 = 7;
    /// `PKEY_CompositeFX_StreamEffectClsid`: a list in place of the one
    /// stream effect (Windows 10 1803 and later).
    pub const COMPOSITE_STREAM: u32 = 13;
    /// `PKEY_CompositeFX_ModeEffectClsid`.
    pub const COMPOSITE_MODE: u32 = 14;
    /// `PKEY_CompositeFX_EndpointEffectClsid`.
    pub const COMPOSITE_ENDPOINT: u32 = 15;
}

/// Where Windows keeps how it is set about the integrity of code.
pub const CODE_INTEGRITY: &str = r"SYSTEM\CurrentControlSet\Control\CI\Policy";

/// How Smart App Control is set, below [`CODE_INTEGRITY`]: 0 is off, 1 on, and
/// 2 that Windows is still making up its mind and blocks nothing.
pub const SMART_APP_CONTROL: &str = "VerifiedAndReputablePolicyState";

/// Name of the value that holds the effect with property id `pid`.
pub fn fx(pid: u32) -> String {
    format!("{FX},{pid}")
}

/// Name of the value that lists the processing modes for the effect with
/// property id `pid` (5, 6 or 7).
pub fn modes(pid: u32) -> String {
    format!("{MODES},{pid}")
}

/// A mode by the name Windows gives it, for showing a list of modes.
pub fn mode_name(guid: &str) -> &str {
    [
        (MODE_DEFAULT, "Default"),
        (MODE_COMMUNICATIONS, "Communications"),
        (MODE_SPEECH, "Speech"),
        // Other modes a driver may list.
        ("{9E90EA20-B493-4FD1-A1A8-7E1361A956CF}", "Raw"),
        ("{4780004E-7133-41D8-8C74-660DADD2C0EE}", "Media"),
        ("{B26FEB0D-EC94-477C-9494-D1AB8E753F6E}", "Movie"),
        ("{9CF2A70B-F377-403B-BD6B-360863E0355C}", "Notification"),
    ]
    .into_iter()
    .find(|(known, _)| known.eq_ignore_ascii_case(guid))
    .map_or(guid, |(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_the_ones_windows_uses() {
        assert_eq!(
            fx_key("{0f0f}"),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{0f0f}\FxProperties"
        );
        assert_eq!(
            class_key(),
            r"SOFTWARE\Classes\CLSID\{00FC2DDE-A6EB-4EA6-AD32-98820846177C}"
        );
        assert_eq!(
            server_key(),
            r"SOFTWARE\Classes\CLSID\{00FC2DDE-A6EB-4EA6-AD32-98820846177C}\InprocServer32"
        );
        assert_eq!(
            apo_key(),
            r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{00FC2DDE-A6EB-4EA6-AD32-98820846177C}"
        );
        assert_eq!(
            fx(pid::ENDPOINT),
            "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7"
        );
        assert_eq!(
            fx(pid::COMPOSITE_STREAM),
            "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13"
        );
        assert_eq!(
            modes(pid::STREAM),
            "{d3993a3f-99c2-4402-b5ec-a92a0367664b},5"
        );
    }

    #[test]
    fn only_the_values_windows_keeps_formats_in_are_taken_for_one() {
        for format in [
            "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},10",
            "{33B83365-AB41-4B3B-8F32-AB8D96168070},2",
            "{624f56de-fd24-473e-814a-de40aacaed16},3",
            "{E4870E26-3cc5-4cd2-ba46-ca0a9a70ed04},0",
        ] {
            assert!(is_format(format), "{format}");
        }
        for other in [
            // The name of the microphone.
            "{a45c254e-df1c-4efd-8020-67d146a850e0},2",
            // The format the user chose.
            "{f19f064d-082c-4e27-bc73-6882a1bb8e4c},0",
            PERIOD,
            // What a driver's installation file asks for.
            "{e4870e26-3cc5-4cd2-ba46-ca0a9a70ed04},3",
            "{e4870e26-3cc5-4cd2-ba46-ca0a9a70ed04},6",
            DISABLE_EFFECTS,
            "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68}",
            "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},",
            "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},+2",
            "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},2,3",
            "{3d6e1656-2e50-4c4c-8d85-d0acae3c6c68},12345678901",
            "",
        ] {
            assert!(!is_format(other), "{other}");
        }
        assert_eq!(
            properties_key("{0f0f}"),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{0f0f}\Properties"
        );
    }

    #[test]
    fn modes_are_shown_by_name() {
        assert_eq!(mode_name(MODE_DEFAULT), "Default");
        assert_eq!(
            mode_name("{98951333-b9cd-48b1-a0a3-ff40682d73f7}"),
            "Communications"
        );
        assert_eq!(mode_name(MODE_SPEECH), "Speech");
        assert_eq!(mode_name("{9E90EA20-B493-4FD1-A1A8-7E1361A956CF}"), "Raw");
        assert_eq!(mode_name("{something else}"), "{something else}");
    }
}
