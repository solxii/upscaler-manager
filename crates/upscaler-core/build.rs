// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Embeds the omniloader DLL when native/omniloader/build.sh has built it (it needs
//! MinGW-w64). Without it the app still builds and leaves out the "several FSR builds"
//! option, as the C# app did.

use std::path::Path;

fn main() {
    let dll =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/omniloader/out/omniloader.dll");
    println!("cargo::rerun-if-changed={}", dll.display());
    println!("cargo::rustc-check-cfg=cfg(omniloader_embedded)");
    if dll.is_file() {
        println!("cargo::rustc-cfg=omniloader_embedded");
        println!(
            "cargo::rustc-env=OMNILOADER_DLL={}",
            dll.canonicalize().unwrap_or(dll).display()
        );
    }
}
