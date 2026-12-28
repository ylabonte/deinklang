//! Exports the two functions of a COM library where Microsoft's linker is
//! used. `src/com.rs` says at its end why rustc does not do it there.

use std::env;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let is = |name: &str, value: &str| env::var(name).is_ok_and(|found| found == value);
    if is("CARGO_CFG_TARGET_OS", "windows") && is("CARGO_CFG_TARGET_ENV", "msvc") {
        for name in ["DllGetClassObject", "DllCanUnloadNow"] {
            println!("cargo::rustc-link-arg-cdylib=/EXPORT:{name},PRIVATE");
        }
    }
}
