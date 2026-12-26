// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
use slint_build::{CompilerConfiguration, EmbedResourcesKind};

fn main() {
    // Fonts and icons go into the binary, so it runs from any folder.
    let config = CompilerConfiguration::new().embed_resources(EmbedResourcesKind::EmbedFiles);
    // Lets tests look at what screen readers are given. Release builds leave it out.
    let debug = std::env::var("PROFILE").as_deref() != Ok("release");
    let config = config.with_debug_info(debug);
    slint_build::compile_with_config("ui/app.slint", config).expect("slint compile failed");
    windows_resource();
}

/// The icon and version details Windows shows for the exe.
fn windows_resource() {
    println!("cargo::rerun-if-env-changed=UPSCALER_MANAGER_VERSION");
    println!("cargo::rerun-if-changed=../../assets/icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = std::env::var("UPSCALER_MANAGER_VERSION")
        .or_else(|_| std::env::var("CARGO_PKG_VERSION"))
        .unwrap_or_default();
    // Windows also wants the version as four 16-bit numbers in one.
    let numbers = version.split(['-', '+']).next().unwrap_or("");
    let packed = numbers
        .split('.')
        .chain(std::iter::repeat("0"))
        .take(4)
        .fold(0u64, |all, n| {
            (all << 16) | u64::from(n.parse::<u16>().unwrap_or(0))
        });
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("../../assets/icons/icon.ico")
        .set("ProductName", "Upscaler Manager")
        .set("FileDescription", "Upscaler Manager")
        .set("OriginalFilename", "UpscalerManager.exe")
        .set("LegalCopyright", "GPL-3.0-or-later")
        .set("FileVersion", &version)
        .set("ProductVersion", &version)
        .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed);
    resource.compile().expect("Windows resource compile failed");
}
