use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The staged folders whose parts are pinned, each with the folder the installer puts it in
/// (`tauri.windows.conf.json`).
const PINNED: [(&str, &str); 3] = [
    ("target/installer-guest", "guest"),
    ("target/cloud-binaries", "binaries"),
    ("target/llama-runtime", "llama-runtime"),
];

/// The programs Cloak starts, as the Mac's `app/manifest.py` pins its parts. Each is pinned
/// with every library in its folder; `src/pins.rs` names the part each program is.
const PROGRAMS: [&str; 6] = [
    "Image",
    "initrd.gz",
    "tor.exe",
    "cloak-near.exe",
    "cloak-sender.exe",
    "llama-server.exe",
];

/// Writes the SHA-256 of each staged program and library, which the app checks before it
/// starts one (`src/pins.rs`). The staging step fills the folders before Cargo runs, only
/// when making an installer, so any other build has no pins.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        for dir in ["target/workspace-agent", "target/web-tools", "target/cloak-cli"] {
            std::fs::create_dir_all(dir).expect("create Windows helper resource directory");
        }
    }
    let mut pins = String::from("&[\n");
    for (staged, folder) in PINNED {
        // Tauri also reads these during ordinary Cargo builds.
        std::fs::create_dir_all(staged).expect("create a staged parts directory");
        println!("cargo:rerun-if-changed={staged}");
        for path in files(Path::new(staged)) {
            let file = path
                .strip_prefix(staged)
                .expect("a staged file is inside its folder")
                .components()
                .map(|part| part.as_os_str().to_str().expect("a staged file name is text"))
                .collect::<Vec<_>>()
                .join("/");
            let library = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"));
            if !library && !PROGRAMS.contains(&file.as_str()) {
                continue;
            }
            let mut hasher = Sha256::new();
            let mut bytes = std::fs::File::open(&path).expect("open a staged part");
            std::io::copy(&mut bytes, &mut hasher).expect("read a staged part");
            let sha256 = format!("{:x}", hasher.finalize());
            writeln!(
                pins,
                "    Pin {{ folder: {folder:?}, file: {file:?}, sha256: {sha256:?} }},"
            )
            .expect("write to a string");
        }
    }
    pins.push(']');
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    std::fs::write(out.join("pins.rs"), pins).expect("write the pins");
    tauri_build::build();
}

/// Every file under `dir`, in name order.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut entries = std::fs::read_dir(dir)
        .expect("read a staged parts directory")
        .map(|entry| entry.expect("read a staged parts entry").path())
        .collect::<Vec<_>>();
    entries.sort();
    entries
        .into_iter()
        .flat_map(|path| if path.is_dir() { files(&path) } else { vec![path] })
        .collect()
}
