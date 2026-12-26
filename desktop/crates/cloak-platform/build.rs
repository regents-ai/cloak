fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/macos_widgetkit.c");
        cc::Build::new()
            .file("src/macos_widgetkit.c")
            .compile("cloak_widgetkit");
    }
}
