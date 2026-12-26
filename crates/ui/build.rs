fn main() {
    println!("cargo:rerun-if-changed=src/drag_wayland.c");
    cc::Build::new()
        .file("src/drag_wayland.c")
        .flag_if_supported("-Wno-unused-parameter")
        .compile("drag_wayland");
    println!("cargo:rustc-link-lib=wayland-client");
    println!("cargo:rustc-link-lib=cairo");
    println!("cargo:rerun-if-changed=src/drag_icon.h");
    // "fluent" follows `Palette.color-scheme`, which theme.rs sets from `scheme = light|dark`
    // (scrollbars, text selection and other std-widgets pieces switch with it).
    // ElementHandle needs Slint metadata even when the distro disables Rust debug assertions.
    let inspect = std::env::var("PROFILE").as_deref() == Ok("debug");
    println!("cargo:rustc-check-cfg=cfg(slint_inspect)");
    if inspect {
        println!("cargo:rustc-cfg=slint_inspect");
    }
    let cfg = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None)
        .with_style("fluent".into())
        .with_debug_info(inspect);
    slint_build::compile_with_config("ui/main.slint", cfg).expect("slint compile failed");
}
