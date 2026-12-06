// Prevents additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    regents_cloak_lib::configure_linux_graphics_env();

    regents_cloak_lib::run();
}
