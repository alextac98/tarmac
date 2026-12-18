use slint_build::{CompilerConfiguration, EmbedResourcesKind};

fn main() {
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-env-changed=CARFLUXOID_VERSION");
    println!("cargo:rerun-if-env-changed=CARFLUXOID_BUILD");

    let embed = if std::env::var_os("CARGO_FEATURE_PREVIEW").is_some() {
        EmbedResourcesKind::EmbedFiles
    } else {
        EmbedResourcesKind::EmbedForSoftwareRenderer
    };

    let config = CompilerConfiguration::new().embed_resources(embed).with_sdf_fonts(true);
    slint_build::compile_with_config("ui/dashboard.slint", config)
        .expect("Failed to compile dashboard.slint");
}
