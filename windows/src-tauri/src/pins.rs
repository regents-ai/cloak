//! SHA-256 verification of staged binaries/libraries against pins emitted by `build.rs`.
use std::io;
use std::path::{Path, PathBuf};
use cloak_core::{control::{Finding, Reason}, sha256_file_hex};

pub type Failure = (Reason, String);
#[derive(Debug)]
pub struct Pin { pub folder: &'static str, pub file: &'static str, pub sha256: &'static str }
pub const PINS: &[Pin] = include!(concat!(env!("OUT_DIR"), "/pins.rs"));

#[derive(Debug, Clone, Copy)]
pub struct Part { pub name: &'static str, folder: &'static str, program: &'static str }

#[cfg(windows)] macro_rules! bin_name { ($w:literal, $u:literal) => { $w }; }
#[cfg(not(windows))] macro_rules! bin_name { ($w:literal, $u:literal) => { $u }; }

pub const KERNEL: Part = Part { name: "kernel", folder: "guest", program: "Image" };
pub const INITRD: Part = Part { name: "initrd", folder: "guest", program: "initrd.gz" };
pub const TOR: Part = Part { name: "tor", folder: "binaries", program: bin_name!("tor.exe", "tor") };
pub const NEAR: Part = Part { name: "near", folder: "binaries", program: bin_name!("cloak-near.exe", "cloak-near") };
pub const SENDER: Part = Part { name: "sender", folder: "binaries", program: bin_name!("cloak-sender.exe", "cloak-sender") };
pub const HANDOFF: Part = Part { name: "handoff", folder: "binaries", program: bin_name!("cloak-handoff.exe", "cloak-handoff") };
pub const WALLET: Part = Part { name: "wallet", folder: "binaries", program: bin_name!("cloak-wallet.exe", "cloak-wallet") };
pub const ZCASH_WALLET: Part = Part { name: "zcash-wallet", folder: "binaries", program: bin_name!("cloak-zcash-wallet.exe", "cloak-zcash-wallet") };
pub const WORKER: Part = Part { name: "worker", folder: "llama-runtime", program: bin_name!("llama-server.exe", "llama-server") };

fn is_shared_library(file: &str) -> bool {
    #[cfg(windows)] { Path::new(file).extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) }
    #[cfg(not(windows))] { is_elf_shared_library(file) }
}

#[cfg(any(not(windows), test))]
fn is_elf_shared_library(file: &str) -> bool {
    let Some(name) = Path::new(file).file_name().and_then(|n| n.to_str()) else { return false; };
    let lower = name.to_ascii_lowercase();
    if [".sig", ".sha256", ".txt", ".json", ".debug"].iter().any(|s| lower.ends_with(s)) { return false; }
    lower.ends_with(".so") || lower.contains(".so.")
}

pub fn finding(pins: &[Pin], part: Part, program: Option<&Path>) -> (Finding, Option<Failure>) {
    let (passed, detail, failure) = match verify(pins, part, program) {
        Ok(detail) => (true, detail, None),
        Err((reason, detail)) => (false, detail.clone(), Some((reason, format!("{}: {detail}", part.name)))),
    };
    (Finding { detail, name: part.name.to_string(), passed }, failure)
}

pub fn check(pins: &[Pin], part: Part, program: Option<&Path>) -> Result<(), Failure> {
    finding(pins, part, program).1.map_or(Ok(()), Err)
}

pub fn is_pinned(pins: &[Pin], part: Part) -> bool {
    pins.iter().any(|p| p.folder == part.folder && p.file == part.program)
}

pub fn expected_sha256(pins: &[Pin], part: Part) -> Option<&'static str> {
    pins.iter().find(|p| p.folder == part.folder && p.file == part.program).map(|p| p.sha256)
}

pub async fn checked(part: Part, program: Option<PathBuf>) -> Result<PathBuf, Failure> {
    tokio::task::spawn_blocking(move || {
        check(PINS, part, program.as_deref())?;
        Ok(program.expect("a part that isn't found fails its check"))
    }).await.map_err(|e| (Reason::PartMissing, format!("{}: cannot check it: {e}", part.name)))?
}

fn verify(pins: &[Pin], part: Part, program: Option<&Path>) -> Result<String, Failure> {
    let in_folder = |p: &&Pin| p.folder == part.folder;
    let Some(pin) = pins.iter().filter(in_folder).find(|p| p.file == part.program) else {
        return Err((Reason::PartMissing, "not pinned in this build".into()));
    };
    let Some(program) = program else { return Err((Reason::PartMissing, format!("{} is missing", part.program))); };
    matches(pin, program)?;
    let mut count = 0usize;
    for lib in pins.iter().filter(in_folder).filter(|p| is_shared_library(p.file)) {
        matches(lib, &program.with_file_name(lib.file))?;
        count += 1;
    }
    let disp = program.display();
    Ok(match count {
        0 => format!("{disp} matches its pin"),
        1 => format!("{disp} and its one library match their pins"),
        n => format!("{disp} and its {n} libraries match their pins"),
    })
}

fn matches(pin: &Pin, path: &Path) -> Result<(), Failure> {
    let digest = sha256_file_hex(path).map_err(|e| {
        let d = if e.kind() == io::ErrorKind::NotFound { format!("{} is missing", path.display()) } else { format!("cannot read {}: {e}", path.display()) };
        (Reason::PartMissing, d)
    })?;
    if digest != pin.sha256 {
        return Err((Reason::PartChanged, format!("{} has sha256 {digest}, pinned {}", path.display(), pin.sha256)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn pin(folder: &'static str, file: &'static str, bytes: &[u8]) -> Pin {
        Pin { folder, file, sha256: Box::leak(format!("{:x}", Sha256::digest(bytes)).into_boxed_str()) }
    }
    fn reason(pins: &[Pin], part: Part, program: Option<&Path>) -> Option<Reason> { check(pins, part, program).err().map(|(r, _)| r) }

    #[test]
    fn a_part_starts_only_when_it_and_its_libraries_match_their_pins() {
        let dir = tempfile::tempdir().unwrap();
        let binaries = dir.path().join("binaries");
        std::fs::create_dir_all(binaries.join("extra")).unwrap();
        let lib_rel = if cfg!(windows) { "extra/libevent.dll" } else { "extra/libevent-2.1.so.7" };
        let (tor, library) = (binaries.join(TOR.program), binaries.join(lib_rel));
        std::fs::write(&tor, b"tor").unwrap();
        std::fs::write(&library, b"libevent").unwrap();
        std::fs::write(binaries.join("cloak.exe"), b"not a part").unwrap();
        let pins = [pin("binaries", TOR.program, b"tor"), pin("binaries", lib_rel, b"libevent"), pin("guest", "initrd.gz", b"other folder")];

        assert_eq!(check(&pins, TOR, Some(&tor)), Ok(()));
        let (f, fail) = finding(&pins, TOR, Some(&tor));
        assert!(f.passed && fail.is_none());

        std::fs::write(&tor, b"tor, changed").unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartChanged));
        let (f, fail) = finding(&pins, TOR, Some(&tor));
        assert!(!f.passed && fail.map(|(r, _)| r) == Some(Reason::PartChanged));
        std::fs::write(&tor, b"tor").unwrap();

        std::fs::write(&library, b"libevent, changed").unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartChanged));
        std::fs::remove_file(&library).unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartMissing));
        std::fs::write(&library, b"libevent").unwrap();
        assert_eq!(check(&pins, TOR, Some(&tor)), Ok(()));

        assert_eq!(reason(&pins, TOR, None), Some(Reason::PartMissing));
        assert_eq!(reason(&pins, TOR, Some(&binaries.join("gone"))), Some(Reason::PartMissing));
        let near = binaries.join(NEAR.program);
        std::fs::write(&near, b"near").unwrap();
        assert_eq!(reason(&pins, NEAR, Some(&near)), Some(Reason::PartMissing));
        assert_eq!(reason(&[], TOR, Some(&tor)), Some(Reason::PartMissing));
        let (f, fail) = finding(&[], TOR, Some(&tor));
        assert!(!f.passed && fail.map(|(r, _)| r) == Some(Reason::PartMissing));
    }

    #[test]
    fn recognizes_linux_unversioned_versioned_and_nested_shared_libraries() {
        for ok in ["libllama.so", "libevent-2.1.so.7", "libcrypto.so.3", "vulkan/libggml-vulkan.so"] { assert!(is_elf_shared_library(ok)); }
        for no in ["tor", "llama-server", "libllama.so.sig", "LICENSE-llama.cpp"] { assert!(!is_elf_shared_library(no)); }
    }
}
