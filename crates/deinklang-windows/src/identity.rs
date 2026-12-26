//! What the audio processing object is called, towards COM and on disk.

/// Class identifier of the audio processing object. Made up for this
/// project (a random version 4 UUID); nothing else may ever use it.
pub const CLSID: u128 = 0x00FC2DDE_A6EB_4EA6_AD32_98820846177C;

/// `IAudioProcessingObject`, the interface the registration names.
/// Source: `MIDL_INTERFACE("FD7F2B29-24D0-4b5c-B177-592C39F9CA10")` in
/// `audioenginebaseapo.h` (Windows SDK).
pub const IID_AUDIO_PROCESSING_OBJECT: u128 = 0xFD7F2B29_24D0_4B5C_B177_592C39F9CA10;

/// The name Windows shows for the effect.
pub const FRIENDLY_NAME: &str = "Deinklang voice chain";

pub const COPYRIGHT: &str = "Deinklang contributors, GPL-3.0-or-later";

/// Version the registration reports. Windows is not known to use it; 1.0
/// is what Microsoft's sample and every installer read for this register.
pub const MAJOR_VERSION: u32 = 1;
pub const MINOR_VERSION: u32 = 0;

/// What the object tells the audio engine about itself (`APO_FLAG` in
/// `audioenginebaseapo.h`): it can work in place (`APO_FLAG_INPLACE`, 1),
/// and input and output have the same number of channels (2), the same
/// rate (4) and the same sample format (8), which together are
/// `APO_FLAG_DEFAULT`.
pub const APO_FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x8;

/// The library that contains the object.
pub const DLL_NAME: &str = "deinklang_apo.dll";

/// Directory below `%ProgramData%` (the shared block, the backup, the log)
/// and below `%ProgramFiles%` (the library).
pub const DIRECTORY: &str = "Deinklang";

/// The shared block, in the directory below `%ProgramData%`.
pub const BLOCK_FILE: &str = "shared.bin";

/// Names a file to use as the shared block in place of the one below
/// `%ProgramData%`. For tests, which must not touch an installation.
pub const BLOCK_PATH_VARIABLE: &str = "DEINKLANG_SHARED_BLOCK";

/// A GUID the way the registry spells it: in braces, upper case.
pub fn guid_string(guid: u128) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:04X}-{:012X}}}",
        guid >> 96,
        (guid >> 80) & 0xFFFF,
        (guid >> 64) & 0xFFFF,
        (guid >> 48) & 0xFFFF,
        guid & 0xFFFF_FFFF_FFFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guid_is_spelled_the_way_the_registry_does() {
        assert_eq!(guid_string(CLSID), "{00FC2DDE-A6EB-4EA6-AD32-98820846177C}");
        assert_eq!(
            guid_string(IID_AUDIO_PROCESSING_OBJECT),
            "{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}"
        );
        // Leading zeros in every group survive.
        assert_eq!(guid_string(1), "{00000000-0000-0000-0000-000000000001}");
    }
}
