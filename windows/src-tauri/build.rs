fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // Tauri also reads its resource directory during ordinary Cargo builds.
        // The bundling hook fills it only when creating an installer.
        std::fs::create_dir_all("target/installer-guest").expect("create guest resource directory");
        std::fs::create_dir_all("target/llama-runtime").expect("create local model resource directory");
        std::fs::create_dir_all("target/web-tools")
            .expect("create website helper resource directory");
    }
    tauri_build::build();
}
