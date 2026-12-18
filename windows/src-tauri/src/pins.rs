//! SHA-256 verification of staged binaries/libraries against pins emitted by `build.rs`.
use std::{io, path::{Path, PathBuf}};
use cloak_core::{control::{Finding, Reason}, sha256_file_hex};

pub type Failure = (Reason, String);
#[derive(Debug)] pub struct Pin { pub folder: &'static str, pub file: &'static str, pub sha256: &'static str }
pub const PINS: &[Pin] = include!(concat!(env!("OUT_DIR"), "/pins.rs"));

#[derive(Debug, Clone, Copy)] pub struct Part { pub name: &'static str, folder: &'static str, program: &'static str }
const fn part(name: &'static str, folder: &'static str, win: &'static str, unix: &'static str) -> Part {
    Part { name, folder, program: if cfg!(windows) { win } else { unix } }
}

pub const KERNEL: Part = part("kernel", "guest", "Image", "Image");
pub const INITRD: Part = part("initrd", "guest", "initrd.gz", "initrd.gz");
pub const TOR: Part = part("tor", "binaries", "tor.exe", "tor");
pub const NEAR: Part = part("near", "binaries", "cloak-near.exe", "cloak-near");
pub const SENDER: Part = part("sender", "binaries", "cloak-sender.exe", "cloak-sender");
pub const HANDOFF: Part = part("handoff", "binaries", "cloak-handoff.exe", "cloak-handoff");
pub const WALLET: Part = part("wallet", "binaries", "cloak-wallet.exe", "cloak-wallet");
pub const ZCASH_WALLET: Part = part("zcash-wallet", "binaries", "cloak-zcash-wallet.exe", "cloak-zcash-wallet");
pub const AGENT_WORKER: Part = part("agent-worker", "binaries", "cloak-agent.exe", "cloak-agent");
pub const WORKER: Part = part("worker", "llama-runtime", "llama-server.exe", "llama-server");

fn is_shared_library(file: &str) -> bool {
    #[cfg(windows)] { Path::new(file).extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) }
    #[cfg(not(windows))] { is_elf_shared_library(file) }
}
#[cfg(any(not(windows), test))]
fn is_elf_shared_library(file: &str) -> bool {
    let Some(lower) = Path::new(file).file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase) else { return false; };
    ![".sig", ".sha256", ".txt", ".json", ".debug"].iter().any(|s| lower.ends_with(s)) && (lower.ends_with(".so") || lower.contains(".so."))
}

pub fn finding(pins: &[Pin], part: Part, program: Option<&Path>) -> (Finding, Option<Failure>) {
    let (passed, detail, failure) = match verify(pins, part, program) {
        Ok(detail) => (true, detail, None),
        Err((reason, detail)) => (false, detail.clone(), Some((reason, format!("{}: {detail}", part.name)))),
    };
    (Finding { detail, name: part.name.into(), passed }, failure)
}
pub fn check(pins: &[Pin], part: Part, program: Option<&Path>) -> Result<(), Failure> { finding(pins, part, program).1.map_or(Ok(()), Err) }
pub fn is_pinned(pins: &[Pin], part: Part) -> bool { expected_sha256(pins, part).is_some() }
pub fn expected_sha256(pins: &[Pin], part: Part) -> Option<&'static str> {
    pins.iter().find(|p| p.folder == part.folder && p.file == part.program).map(|p| p.sha256)
}
pub async fn checked(part: Part, program: Option<PathBuf>) -> Result<PathBuf, Failure> {
    tokio::task::spawn_blocking(move || { check(PINS, part, program.as_deref())?; Ok(program.expect("a part that isn't found fails its check")) })
        .await.map_err(|e| (Reason::PartMissing, format!("{}: cannot check it: {e}", part.name)))?
}

fn verify(pins: &[Pin], part: Part, program: Option<&Path>) -> Result<String, Failure> {
    let in_folder = |p: &&Pin| p.folder == part.folder;
    let Some(pin) = pins.iter().filter(in_folder).find(|p| p.file == part.program) else { return Err((Reason::PartMissing, "not pinned in this build".into())); };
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
    if digest != pin.sha256 { return Err((Reason::PartChanged, format!("{} has sha256 {digest}, pinned {}", path.display(), pin.sha256))); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(folder: &'static str, file: &'static str, bytes: &[u8]) -> Pin {
        Pin { folder, file, sha256: Box::leak(cloak_core::trust_bundle::sha256_hex(bytes).into_boxed_str()) }
    }
    fn reason(pins: &[Pin], part: Part, program: Option<&Path>) -> Option<Reason> { check(pins, part, program).err().map(|(r, _)| r) }

    #[test]
    fn pins_verify_parts_libraries_and_linux_elf_names() {
        let dir = tempfile::tempdir().unwrap();
        let binaries = dir.path().join("binaries");
        std::fs::create_dir_all(binaries.join("extra")).unwrap();
        let lib_rel = if cfg!(windows) { "extra/libevent.dll" } else { "extra/libevent-2.1.so.7" };
        let (tor, lib, near) = (binaries.join(TOR.program), binaries.join(lib_rel), binaries.join(NEAR.program));
        for (p, b) in [(&tor, &b"tor"[..]), (&lib, &b"libevent"[..]), (&binaries.join("cloak.exe"), &b"not a part"[..]), (&near, &b"near"[..])] {
            std::fs::write(p, b).unwrap();
        }
        let pins = [pin("binaries", TOR.program, b"tor"), pin("binaries", lib_rel, b"libevent"), pin("guest", "initrd.gz", b"other folder")];

        assert_eq!(check(&pins, TOR, Some(&tor)), Ok(()));
        let (f, fail) = finding(&pins, TOR, Some(&tor));
        assert!(f.passed && fail.is_none());

        std::fs::write(&tor, b"tor, changed").unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartChanged));
        let (f, fail) = finding(&pins, TOR, Some(&tor));
        assert!(!f.passed && fail.map(|(r, _)| r) == Some(Reason::PartChanged));
        std::fs::write(&tor, b"tor").unwrap();

        std::fs::write(&lib, b"libevent, changed").unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartChanged));
        std::fs::remove_file(&lib).unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartMissing));
        std::fs::write(&lib, b"libevent").unwrap();
        assert_eq!(check(&pins, TOR, Some(&tor)), Ok(()));

        for (ps, part, path) in [(&pins[..], TOR, None), (&pins[..], TOR, Some(binaries.join("gone"))), (&pins[..], NEAR, Some(near)), (&[][..], TOR, Some(tor.clone()))] {
            assert_eq!(reason(ps, part, path.as_deref()), Some(Reason::PartMissing));
        }
        let (f, fail) = finding(&[], TOR, Some(&tor));
        assert!(!f.passed && fail.map(|(r, _)| r) == Some(Reason::PartMissing));
        for ok in ["libllama.so", "libevent-2.1.so.7", "libcrypto.so.3", "vulkan/libggml-vulkan.so"] { assert!(is_elf_shared_library(ok)); }
        for no in ["tor", "llama-server", "libllama.so.sig", "LICENSE-llama.cpp"] { assert!(!is_elf_shared_library(no)); }
    }
}
