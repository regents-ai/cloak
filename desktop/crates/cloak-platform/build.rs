fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/macos_widgetkit.c");
        cc::Build::new()
            .file("src/macos_widgetkit.c")
            .compile("cloak_widgetkit");
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
            println!("cargo:rerun-if-changed=src/macos_sealed_guest.m");
            println!("cargo:rustc-link-lib=framework=Virtualization");
            cc::Build::new()
                .file("src/macos_sealed_guest.m")
                .flag("-fobjc-arc")
                .flag("-fblocks")
                .compile("cloak_sealed_guest");
        }
    }
}
