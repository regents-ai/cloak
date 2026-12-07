//! Each part Cloak starts is checked against the SHA-256 this build was made with, before it
//! starts (plan row 144), as the Mac checks `app/manifest.py`'s pins (`Checks.pinCheck`,
//! `app/Sources/CloakSupervisor/Checks.swift:107`). `build.rs` writes the pins from the
//! staged parts.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use cloak_core::control::{Finding, Reason};
use sha2::{Digest, Sha256};

/// A part that can't start: why, and the technical detail.
pub type Failure = (Reason, String);

/// One pinned file: the installer's folder it is in, its path there, and its SHA-256.
#[derive(Debug)]
pub struct Pin {
    pub folder: &'static str,
    pub file: &'static str,
    pub sha256: &'static str,
}

/// This build's pins; none in a build made without the staged parts.
pub const PINS: &[Pin] = include!(concat!(env!("OUT_DIR"), "/pins.rs"));

/// A part Cloak starts: its name in `cloak doctor`, the installer's folder it is in and its
/// program there (`build.rs` pins each program). Windows loads a program's libraries from
/// the program's own folder first, so each library pinned in that folder is checked with it.
#[derive(Debug, Clone, Copy)]
pub struct Part {
    pub name: &'static str,
    folder: &'static str,
    program: &'static str,
}

pub const KERNEL: Part = Part {
    name: "kernel",
    folder: "guest",
    program: "Image",
};
pub const INITRD: Part = Part {
    name: "initrd",
    folder: "guest",
    program: "initrd.gz",
};
pub const TOR: Part = Part {
    name: "tor",
    folder: "binaries",
    #[cfg(windows)]
    program: "tor.exe",
    #[cfg(not(windows))]
    program: "tor",
};
pub const NEAR: Part = Part {
    name: "near",
    folder: "binaries",
    #[cfg(windows)]
    program: "cloak-near.exe",
    #[cfg(not(windows))]
    program: "cloak-near",
};
pub const SENDER: Part = Part {
    name: "sender",
    folder: "binaries",
    #[cfg(windows)]
    program: "cloak-sender.exe",
    #[cfg(not(windows))]
    program: "cloak-sender",
};
pub const HANDOFF: Part = Part {
    name: "handoff",
    folder: "binaries",
    #[cfg(windows)]
    program: "cloak-handoff.exe",
    #[cfg(not(windows))]
    program: "cloak-handoff",
};
pub const WORKER: Part = Part {
    name: "worker",
    folder: "llama-runtime",
    #[cfg(windows)]
    program: "llama-server.exe",
    #[cfg(not(windows))]
    program: "llama-server",
};
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub const FIRECRACKER: Part = Part {
    name: "firecracker",
    folder: "binaries",
    program: "firecracker",
};

fn is_shared_library(file: &str) -> bool {
    #[cfg(windows)]
    {
        Path::new(file)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dll"))
    }
    #[cfg(not(windows))]
    {
        is_elf_shared_library(file)
    }
}

#[cfg(any(not(windows), test))]
fn is_elf_shared_library(file: &str) -> bool {
    let Some(name) = Path::new(file).file_name().and_then(|n| n.to_str()) else {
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

/// `cloak doctor`'s line for `part` at `program`, the file Cloak would run, with the failure
/// it gives a start: as the Mac, no pin or no file is a missing part, and other bytes a
/// changed one.
pub fn finding(pins: &[Pin], part: Part, program: Option<&Path>) -> (Finding, Option<Failure>) {
    let (passed, detail, failure) = match verify(pins, part, program) {
        Ok(detail) => (true, detail, None),
        Err((reason, detail)) => {
            let failure = (reason, format!("{}: {detail}", part.name));
            (false, detail, Some(failure))
        }
    };
    let finding = Finding {
        detail,
        name: part.name.to_string(),
        passed,
    };
    (finding, failure)
}

/// Checks `part` at `program`, the file Cloak would run, before it starts.
pub fn check(pins: &[Pin], part: Part, program: Option<&Path>) -> Result<(), Failure> {
    finding(pins, part, program).1.map_or(Ok(()), Err)
}

/// Whether `part`'s executable has a SHA-256 pin baked into `pins`.
pub fn is_pinned(pins: &[Pin], part: Part) -> bool {
    pins.iter()
        .any(|pin| pin.folder == part.folder && pin.file == part.program)
}

/// Checks `part` at `program` against this build's pins on a thread of its own, away from
/// the async runtime, and answers the program to run once it matches.
pub async fn checked(part: Part, program: Option<PathBuf>) -> Result<PathBuf, Failure> {
    tokio::task::spawn_blocking(move || {
        check(PINS, part, program.as_deref())?;
        Ok(program.expect("a part that isn't found fails its check"))
    })
    .await
    .map_err(|error| (Reason::PartMissing, format!("{}: cannot check it: {error}", part.name)))?
}

/// What matched, or why `part` can't start.
fn verify(pins: &[Pin], part: Part, program: Option<&Path>) -> Result<String, Failure> {
    let in_folder = |pin: &&Pin| pin.folder == part.folder;
    let Some(pin) = pins
        .iter()
        .filter(in_folder)
        .find(|pin| pin.file == part.program)
    else {
        return Err((Reason::PartMissing, "not pinned in this build".to_string()));
    };
    let Some(program) = program else {
        return Err((Reason::PartMissing, format!("{} is missing", part.program)));
    };
    matches(pin, program)?;
    let libraries = pins
        .iter()
        .filter(in_folder)
        .filter(|pin| is_shared_library(pin.file));
    let mut count = 0;
    for library in libraries {
        matches(library, &program.with_file_name(library.file))?;
        count += 1;
    }
    let program = program.display();
    Ok(match count {
        0 => format!("{program} matches its pin"),
        1 => format!("{program} and its one library match their pins"),
        count => format!("{program} and its {count} libraries match their pins"),
    })
}

fn matches(pin: &Pin, path: &Path) -> Result<(), Failure> {
    let digest = sha256(path).map_err(|error| {
        let detail = match error.kind() {
            io::ErrorKind::NotFound => format!("{} is missing", path.display()),
            _ => format!("cannot read {}: {error}", path.display()),
        };
        (Reason::PartMissing, detail)
    })?;
    if digest != pin.sha256 {
        let detail = format!("{} has sha256 {digest}, pinned {}", path.display(), pin.sha256);
        return Err((Reason::PartChanged, detail));
    }
    Ok(())
}

fn sha256(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pin for `bytes` at `file` in `folder`.
    fn pin(folder: &'static str, file: &'static str, bytes: &[u8]) -> Pin {
        let sha256 = format!("{:x}", Sha256::digest(bytes));
        Pin {
            folder,
            file,
            sha256: Box::leak(sha256.into_boxed_str()),
        }
    }

    fn reason(pins: &[Pin], part: Part, program: Option<&Path>) -> Option<Reason> {
        check(pins, part, program).err().map(|(reason, _)| reason)
    }

    /// A part starts only when it and each library beside it match the pins: a changed
    /// file is a changed part, and no pin or no file a missing one. `cloak doctor` reports
    /// each the same way.
    #[test]
    fn a_part_starts_only_when_it_and_its_libraries_match_their_pins() {
        let dir = tempfile::tempdir().unwrap();
        let binaries = dir.path().join("binaries");
        std::fs::create_dir_all(binaries.join("extra")).unwrap();
        let tor_name = TOR.program;
        let near_name = NEAR.program;
        let lib_rel = if cfg!(windows) {
            "extra/libevent.dll"
        } else {
            "extra/libevent-2.1.so.7"
        };
        let tor = binaries.join(tor_name);
        let library = binaries.join(lib_rel);
        std::fs::write(&tor, b"tor").unwrap();
        std::fs::write(&library, b"libevent").unwrap();
        std::fs::write(binaries.join("cloak.exe"), b"not a part").unwrap();
        let pins = [
            pin("binaries", tor_name, b"tor"),
            pin("binaries", lib_rel, b"libevent"),
            pin("guest", "initrd.gz", b"other folder"),
        ];

        assert_eq!(check(&pins, TOR, Some(&tor)), Ok(()));
        let (found, failure) = finding(&pins, TOR, Some(&tor));
        assert!(found.passed && failure.is_none());

        std::fs::write(&tor, b"tor, changed").unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartChanged));
        let (found, failure) = finding(&pins, TOR, Some(&tor));
        assert!(!found.passed);
        assert_eq!(failure.map(|(reason, _)| reason), Some(Reason::PartChanged));
        std::fs::write(&tor, b"tor").unwrap();

        std::fs::write(&library, b"libevent, changed").unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartChanged));
        std::fs::remove_file(&library).unwrap();
        assert_eq!(reason(&pins, TOR, Some(&tor)), Some(Reason::PartMissing));
        std::fs::write(&library, b"libevent").unwrap();
        assert_eq!(check(&pins, TOR, Some(&tor)), Ok(()));

        // No file found, no pin for the part, or a build with no pins at all.
        assert_eq!(reason(&pins, TOR, None), Some(Reason::PartMissing));
        assert_eq!(reason(&pins, TOR, Some(&binaries.join("gone"))), Some(Reason::PartMissing));
        let near = binaries.join(near_name);
        std::fs::write(&near, b"near").unwrap();
        assert_eq!(reason(&pins, NEAR, Some(&near)), Some(Reason::PartMissing));
        assert_eq!(reason(&[], TOR, Some(&tor)), Some(Reason::PartMissing));
        let (found, failure) = finding(&[], TOR, Some(&tor));
        assert!(!found.passed);
        assert_eq!(failure.map(|(reason, _)| reason), Some(Reason::PartMissing));
    }

    #[test]
    fn recognizes_linux_unversioned_versioned_and_nested_shared_libraries() {
        assert!(is_elf_shared_library("libllama.so"));
        assert!(is_elf_shared_library("libevent-2.1.so.7"));
        assert!(is_elf_shared_library("libcrypto.so.3"));
        assert!(is_elf_shared_library("vulkan/libggml-vulkan.so"));
        assert!(!is_elf_shared_library("tor"));
        assert!(!is_elf_shared_library("llama-server"));
        assert!(!is_elf_shared_library("libllama.so.sig"));
        assert!(!is_elf_shared_library("LICENSE-llama.cpp"));
    }
}
