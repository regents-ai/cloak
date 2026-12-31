//! Verified speech downloads. Each model owns its directory, partial files and receipt.
use crate::models::{ModelFileSpec, partial_downloaded_bytes};
use crate::sha256_file_hex;
use crate::storage::reject_symlink_path;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const SUPERTONIC_REPO: &str = "Supertone/supertonic-3";
pub const SUPERTONIC_REVISION: &str = "3cadd1ee6394adea1bd021217a0e650ede09a323";
pub const SUPERTONIC_MODEL_ID: &str = "supertonic-3";

pub(super) const TINYASR_PINS: [(&str, u64, &str); 3] = [
    (
        "en-es-it-pt.tzf.gz",
        32_201_841,
        "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20",
    ),
    (
        "silero_vad.onnx.gz",
        1_936_861,
        "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
    ),
    (
        "tinylid.bin.gz",
        3_877_996,
        "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876",
    ),
];

const SUPERTONIC_PINS: [(&str, u64, &str); 7] = [
    (
        "onnx/duration_predictor.onnx",
        3_700_147,
        "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db",
    ),
    (
        "onnx/text_encoder.onnx",
        36_416_150,
        "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff",
    ),
    (
        "onnx/vector_estimator.onnx",
        256_534_781,
        "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c",
    ),
    (
        "onnx/vocoder.onnx",
        101_424_195,
        "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba",
    ),
    (
        "onnx/tts.json",
        8_253,
        "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09",
    ),
    (
        "onnx/unicode_indexer.json",
        277_676,
        "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f",
    ),
    (
        "voice_styles/F1.json",
        292_046,
        "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2",
    ),
];

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum VoicePackState {
    #[default]
    NotInstalled,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: u64,
        current_file: Option<String>,
    },
    Paused {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    Ready {
        loaded: bool,
    },
    Failed {
        reason: String,
    },
    NeedsRepair {
        reason: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoicePack {
    TinyAsr,
    Supertonic,
}

impl VoicePack {
    pub const fn id(self) -> &'static str {
        match self {
            Self::TinyAsr => "tinyasr-en-es-it-pt",
            Self::Supertonic => SUPERTONIC_MODEL_ID,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::TinyAsr => "TinyASR",
            Self::Supertonic => "Supertonic 3",
        }
    }

    pub fn pins(self) -> &'static [(&'static str, u64, &'static str)] {
        match self {
            Self::TinyAsr => &TINYASR_PINS,
            Self::Supertonic => &SUPERTONIC_PINS,
        }
    }

    pub fn total(self) -> u64 {
        self.pins().iter().map(|p| p.1).sum()
    }

    pub const fn repo(self) -> &'static str {
        match self {
            Self::TinyAsr => "TelegramMessenger/TinyASR",
            Self::Supertonic => SUPERTONIC_REPO,
        }
    }

    pub fn files(self) -> Vec<ModelFileSpec> {
        let (prefix, revision) = match self {
            Self::TinyAsr => ("models/", "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239"),
            Self::Supertonic => ("", SUPERTONIC_REVISION),
        };
        self.pins()
            .iter()
            .map(|&(rel, bytes, sha)| ModelFileSpec {
                path: rel.to_owned(),
                remote_path: format!("{prefix}{rel}"),
                source_repo: self.repo().to_owned(),
                source_revision: revision.to_owned(),
                size: bytes,
                sha256: sha.to_owned(),
            })
            .collect()
    }

    fn remove_incomplete_download_files(self, root: &Path) -> std::io::Result<()> {
        let remove = |path: &Path| {
            if !path.starts_with(root) {
                return Err(std::io::Error::other("Invalid voice pack path."));
            }
            reject_symlink_path(path)?;
            match fs::symlink_metadata(path) {
                Ok(meta) if meta.is_file() => fs::remove_file(path),
                Ok(_) => Err(std::io::Error::other("Expected a regular voice pack file.")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        };
        let all_present = self.files_present(root);
        for &(rel, _, _) in self.pins() {
            let dest = root.join(rel);
            let part = with_suffix(&dest, ".part");
            remove(&part)?;
            remove(&with_suffix(&part, ".json"))?;
            if !all_present {
                remove(&dest)?;
            }
        }
        if !all_present {
            remove_pack_dir(root)?;
        }
        Ok(())
    }

    pub fn clean(self, root: &Path, loaded: bool, remove_pack: bool) -> VoicePackState {
        let res = if remove_pack {
            remove_pack_dir(root)
        } else {
            self.remove_incomplete_download_files(root)
        };
        let disk = self.scan(root, loaded);
        if res.is_err() {
            return VoicePackState::Failed {
            reason:
                "Some voice pack files could not be removed. Check file permissions and try again."
                    .into(),
        };
        }
        disk
    }

    pub fn scan(self, root: &Path, loaded: bool) -> VoicePackState {
        if !root.exists() {
            return VoicePackState::NotInstalled;
        }
        let (mut downloaded, mut all_present, mut has_any) = (0u64, true, false);
        for &(rel, bytes, _) in self.pins() {
            if safe_regular_file_size(&root.join(rel)) == Some(bytes) {
                downloaded = downloaded.saturating_add(bytes);
                has_any = true;
                continue;
            }
            all_present = false;
            let part = with_suffix(&root.join(rel), ".part");
            if reject_symlink_path(&part).is_ok()
                && reject_symlink_path(&with_suffix(&part, ".json")).is_ok()
                && part.is_file()
            {
                let got = partial_downloaded_bytes(&part, bytes);
                downloaded = downloaded.saturating_add(got);
                has_any |= got > 0;
            }
        }
        if all_present {
            VoicePackState::Ready { loaded }
        } else if has_any {
            VoicePackState::Paused {
                downloaded_bytes: downloaded.min(self.total()),
                total_bytes: self.total(),
            }
        } else {
            VoicePackState::NotInstalled
        }
    }

    pub fn files_present(self, root: &Path) -> bool {
        self.pins()
            .iter()
            .all(|&(rel, bytes, _)| safe_regular_file_size(&root.join(rel)) == Some(bytes))
    }

    pub fn verify(self, root: &Path) -> bool {
        self.pins().iter().all(|&(rel, bytes, sha)| {
            let path = root.join(rel);
            safe_regular_file_size(&path) == Some(bytes)
                && sha256_file_hex(&path).is_ok_and(|hex| hex.eq_ignore_ascii_case(sha))
        })
    }
}

fn safe_regular_file_size(path: &Path) -> Option<u64> {
    reject_symlink_path(path).ok()?;
    let meta = fs::symlink_metadata(path).ok()?;
    meta.is_file().then_some(meta.len())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_owned();
    os.push(suffix);
    os.into()
}

fn remove_pack_dir(root: &Path) -> std::io::Result<()> {
    reject_symlink_path(root)?;
    if root.try_exists()? {
        fs::remove_dir_all(root)?;
    }
    Ok(())
}
