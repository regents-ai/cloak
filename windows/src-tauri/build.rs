use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The staged folders whose parts are pinned, each with the folder the installer puts it in
/// (`tauri.windows.conf.json` / `tauri.linux.release.conf.json`).
const PINNED: [(&str, &str); 3] = [
    ("target/installer-guest", "guest"),
    ("target/cloud-binaries", "binaries"),
    ("target/llama-runtime", "llama-runtime"),
];

/// The Windows programs Cloak starts, as the Mac's `app/manifest.py` pins its parts. Each is
/// pinned with every `.dll` library in its folder; `src/pins.rs` names the part each program is.
const WINDOWS_PROGRAMS: [&str; 9] = [
    "Image",
    "initrd.gz",
    "tor.exe",
    "cloak-near.exe",
    "cloak-sender.exe",
    "cloak-handoff.exe",
    "cloak-wallet.exe",
    "cloak-zcash-wallet.exe",
    "llama-server.exe",
];

/// The Linux ELF programs and guest images Cloak starts. Each is pinned with every `.so` /
/// `.so.*` shared library in its folder (`src/pins.rs`).
const LINUX_PROGRAMS: [&str; 11] = [
    "Image",
    "vmlinux",
    "initrd.gz",
    "tor",
    "cloak-near",
    "cloak-sender",
    "cloak-handoff",
    "cloak-wallet",
    "cloak-zcash-wallet",
    "llama-server",
    "firecracker",
];

fn is_shared_library(file: &str, target_os: &str) -> bool {
    let path = Path::new(file);
    if target_os == "windows" {
        return path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"));
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".sig")
        || lower.ends_with(".sha256")
        || lower.ends_with(".txt")
        || lower.ends_with(".json")
        || lower.ends_with(".debug")
    {
        return false;
    }
    lower.ends_with(".so") || lower.contains(".so.")
}

/// Writes the SHA-256 of each staged program and library, which the app checks before it
/// starts one (`src/pins.rs`). The staging step fills the folders before Cargo runs, only
/// when making an installer, so any other build has no pins.
fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if matches!(target_os.as_str(), "windows" | "linux") {
        for dir in ["target/workspace-agent", "target/web-tools", "target/cloak-cli"] {
            std::fs::create_dir_all(dir).expect("create helper resource directory");
        }
    }
    let programs: &[&str] = if target_os == "windows" {
        &WINDOWS_PROGRAMS
    } else {
        &LINUX_PROGRAMS
    };
    let mut pins = String::from("&[\n");
    for (staged, folder) in PINNED {
        // Tauri also reads these during ordinary Cargo builds.
        std::fs::create_dir_all(staged).expect("create a staged parts directory");
        println!("cargo:rerun-if-changed={staged}");
        for path in files(Path::new(staged)) {
            if !path.is_file() {
                continue;
            }
            let file = path
                .strip_prefix(staged)
                .expect("a staged file is inside its folder")
                .components()
                .map(|part| part.as_os_str().to_str().expect("a staged file name is text"))
                .collect::<Vec<_>>()
                .join("/");
            let library = is_shared_library(&file, &target_os);
            if !library && !programs.contains(&file.as_str()) {
                continue;
            }
            println!("cargo:rerun-if-changed={}", path.display());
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
    if target_os == "windows"
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // Embed Common Controls v6 in all MSVC link targets (including `--lib` unit test
        // harnesses, which `tauri-winres` skips) to prevent `STATUS_ENTRYPOINT_NOT_FOUND`
        // (`0xc0000139`) on `comctl32.dll` (`TaskDialogIndirect`) while avoiding duplicate
        // `RT_MANIFEST` resources on app binaries.
        let manifest_path = out.join("windows-app-manifest.xml");
        std::fs::write(
            &manifest_path,
            concat!(
                "<assembly xmlns=\"urn:schemas-microsoft-com:asm.v1\" manifestVersion=\"1.0\">\n",
                "  <dependency><dependentAssembly><assemblyIdentity\n",
                "    type=\"win32\" name=\"Microsoft.Windows.Common-Controls\" version=\"6.0.0.0\"\n",
                "    processorArchitecture=\"*\" publicKeyToken=\"6595b64144ccf1df\" language=\"*\"/>\n",
                "  </dependentAssembly></dependency>\n",
                "</assembly>\n",
            ),
        )
        .expect("write Windows Common Controls v6 manifest");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest_path.display());
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
        )
        .expect("failed to run tauri-build");
    } else {
        tauri_build::build();
    }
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
