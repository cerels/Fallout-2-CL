//! Compiles the Slint UI (`ui/*.slint`) into Rust at build time, with every image and font it
//! references embedded, so the launcher stays one self-contained binary
//! (`docs/adr/0017-slint-replaces-egui.md`).

fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles)
        .with_style("fluent-dark".into());
    slint_build::compile_with_config("app.slint", config).expect("the Slint UI should compile");
}
