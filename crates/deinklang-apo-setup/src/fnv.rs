//! The number that tells one build of the effect from another: the 64-bit
//! FNV-1a hash of the library's bytes (the constants are those of the
//! algorithm's authors). It names a build and protects nothing: whoever can
//! exchange the library where it is installed is an administrator anyway.
//!
//! A file of its own because `build.rs` works the number out as well.

pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}
