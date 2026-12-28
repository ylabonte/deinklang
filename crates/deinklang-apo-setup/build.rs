//! Gives the program file its version and manifest on Windows, and puts the
//! effect into it, so that no library lies next to the program for anybody
//! to exchange, and so that the program knows which build of the effect is
//! its own.
//!
//! `DEINKLANG_APO_DLL` names the library; `ci/build-windows.sh` builds it
//! first and sets that. Without it the setup is built without an effect
//! and says so when it is asked to install one (`src/library.rs`).

use std::path::{Path, PathBuf};

#[path = "src/fnv.rs"]
mod fnv;
#[path = "../deinklang-windows/build/resources.rs"]
mod resources;

const VARIABLE: &str = "DEINKLANG_APO_DLL";

fn main() {
    resources::embed("deinklang-apo-setup", "Deinklang setup", None);
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/fnv.rs");
    println!("cargo::rerun-if-env-changed={VARIABLE}");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let named = std::env::var_os(VARIABLE).filter(|path| !path.is_empty());
    let (bytes, build) = match named {
        Some(library) => embed_library(Path::new(&library), &out),
        None => ("None".to_owned(), "None".to_owned()),
    };
    let source = format!(
        "static BYTES: Option<&[u8]> = {bytes};\n\n\
         /// The build of the effect this program carries.\n\
         pub const BUILD: Option<u64> = {build};\n"
    );
    std::fs::write(out.join("library.rs"), source).expect("OUT_DIR can be written");
}

/// Copies the library to where the compiler finds it and returns the two
/// values as source text.
fn embed_library(library: &Path, out: &Path) -> (String, String) {
    println!("cargo::rerun-if-changed={}", library.display());
    let bytes = std::fs::read(library)
        .unwrap_or_else(|error| panic!("{VARIABLE}: {}: {error}", library.display()));
    std::fs::write(out.join("effect.dll"), &bytes).expect("OUT_DIR can be written");
    (
        r#"Some(include_bytes!(concat!(env!("OUT_DIR"), "/effect.dll")))"#.to_owned(),
        format!("Some({:#018x})", fnv::fnv1a(&bytes)),
    )
}
