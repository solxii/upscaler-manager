// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
use slint_build::{CompilerConfiguration, EmbedResourcesKind};

fn main() {
    // Fonts and icons go into the binary, so it runs from any folder.
    let config = CompilerConfiguration::new().embed_resources(EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/app.slint", config).expect("slint compile failed");
}
