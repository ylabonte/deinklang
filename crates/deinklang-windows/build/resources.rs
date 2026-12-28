//! What Windows shows of a program file and goes by before the program
//! runs: icon, version and manifest. A part of the build scripts of the
//! programs, not of the crate next to it.
//!
//! The effect gets none of this: a manifest is among the reasons Microsoft
//! names for the audio engine not loading a library.

use std::path::Path;

/// Embeds the resources into the program `name`, which the properties of
/// the file and the task manager call `description`. Does nothing for any
/// other system than Windows. The resource compiler is that of the
/// toolchain: `rc.exe` of the Windows SDK, or `llvm-windres`.
pub fn embed(name: &str, description: &str, icon: Option<&str>) {
    let manifest = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../deinklang-windows/build/program.manifest"
    );
    println!("cargo:rerun-if-changed={manifest}");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../deinklang-windows/build/resources.rs");
    if let Some(icon) = icon {
        println!("cargo:rerun-if-changed={icon}");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    assert!(Path::new(manifest).exists(), "{manifest} is missing");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set("ProductName", "Deinklang")
        .set("FileDescription", description)
        .set("OriginalFilename", &format!("{name}.exe"))
        .set("InternalName", name)
        .set(
            "LegalCopyright",
            "Free software under the GNU GPL, version 3 or later",
        )
        // English (United States), which is what the descriptions are in.
        .set_language(0x0409)
        .set_manifest_file(manifest);
    if let Some(icon) = icon {
        resource.set_icon(icon);
    }
    if let Err(error) = resource.compile_for(name) {
        panic!("the resources of {name} could not be compiled: {error}");
    }
}
