use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use sha2::{Digest, Sha256};

const PINNED: [(&str, &str); 3] = [("target/installer-guest", "guest"), ("target/cloud-binaries", "binaries"), ("target/llama-runtime", "llama-runtime")];
const WINDOWS_PROGRAMS: [&str; 10] = [
    "Image",
    "initrd.gz",
    "tor.exe",
    "cloak-near.exe",
    "cloak-sender.exe",
    "cloak-handoff.exe",
    "cloak-wallet.exe",
    "cloak-zcash-wallet.exe",
    "cloak-agent.exe",
    "llama-server.exe",
];
const LINUX_PROGRAMS: [&str; 12] = [
    "Image",
    "vmlinux",
    "initrd.gz",
    "tor",
    "cloak-near",
    "cloak-sender",
    "cloak-handoff",
    "cloak-wallet",
    "cloak-zcash-wallet",
    "cloak-agent",
    "llama-server",
    "firecracker",
];

fn is_shared_library(file: &str, target_os: &str) -> bool {
    let path = Path::new(file);
    if target_os == "windows" { return path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")); }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false; };
    let lower = name.to_ascii_lowercase();
    if [".sig", ".sha256", ".txt", ".json", ".debug"].iter().any(|s| lower.ends_with(s)) { return false; }
    lower.ends_with(".so") || lower.contains(".so.")
}

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if matches!(target_os.as_str(), "windows" | "linux") {
        for dir in ["target/web-tools", "target/cloak-cli"] { std::fs::create_dir_all(dir).expect("create helper resource directory"); }
    }
    let programs: &[&str] = if target_os == "windows" { &WINDOWS_PROGRAMS } else { &LINUX_PROGRAMS };
    let mut pins = String::from("&[\n");
    for (staged, folder) in PINNED {
        std::fs::create_dir_all(staged).expect("create a staged parts directory");
        println!("cargo:rerun-if-changed={staged}");
        for path in files(Path::new(staged)) {
            if !path.is_file() { continue; }
            let file = path.strip_prefix(staged).expect("a staged file is inside its folder").components()
                .map(|p| p.as_os_str().to_str().expect("a staged file name is text")).collect::<Vec<_>>().join("/");
            if !is_shared_library(&file, &target_os) && !programs.contains(&file.as_str()) { continue; }
            println!("cargo:rerun-if-changed={}", path.display());
            use std::io::Read;
            let mut input = std::fs::File::open(&path).expect("open a staged part");
            let mut hasher = Sha256::new();
            let mut buf = [0; 64 * 1024];
            loop {
                let n = input.read(&mut buf).expect("read a staged part");
                if n == 0 { break; }
                hasher.update(&buf[..n]);
            }
            let sha256 = hex::encode(hasher.finalize());
            writeln!(pins, "    Pin {{ folder: {folder:?}, file: {file:?}, sha256: {sha256:?} }},").expect("write to a string");
        }
    }
    pins.push(']');
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    std::fs::write(out.join("pins.rs"), pins).expect("write the pins");
    if target_os == "windows" && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let manifest_path = out.join("windows-app-manifest.xml");
        std::fs::write(&manifest_path, concat!(
            "<assembly xmlns=\"urn:schemas-microsoft-com:asm.v1\" manifestVersion=\"1.0\">\n",
            "  <dependency><dependentAssembly><assemblyIdentity\n",
            "    type=\"win32\" name=\"Microsoft.Windows.Common-Controls\" version=\"6.0.0.0\"\n",
            "    processorArchitecture=\"*\" publicKeyToken=\"6595b64144ccf1df\" language=\"*\"/>\n",
            "  </dependentAssembly></dependency>\n</assembly>\n",
        )).expect("write Windows Common Controls v6 manifest");
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest_path.display());
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest())).expect("failed to run tauri-build");
    } else {
        tauri_build::build();
    }
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).expect("read a staged parts directory").map(|e| e.expect("read a staged parts entry").path()).collect();
    entries.sort();
    entries.into_iter().flat_map(|p| if p.is_dir() { files(&p) } else { vec![p] }).collect()
}
