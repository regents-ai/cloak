//! Runtime pack entries shared by the installer, local tools and app services.

#[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
use super::{env_override_binary, is_valid_sha256_hex, locate_bundled_manifest};
#[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
use crate::app_platform::{DEFAULT_JOURNAL_MAX_BYTES, read_bounded_json};
#[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
use crate::storage::reject_symlink_path;
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RuntimeManifestDoc {
    #[serde(default, alias = "targetOs")]
    pub target_os: Option<String>,
    #[serde(default, alias = "targetArch")]
    pub target_arch: Option<String>,
    #[serde(default)]
    pub pins: Vec<RuntimeManifestPin>,
    #[serde(default, alias = "runtimePacks")]
    pub runtime_packs: Vec<RuntimeManifestPack>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeManifestPin {
    pub part: String,
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeManifestPack {
    pub id: String,
    #[serde(default, alias = "targetOs")]
    pub target_os: Option<String>,
    #[serde(default, alias = "targetArch")]
    pub target_arch: Option<String>,
    #[serde(default, alias = "archiveUrl")]
    pub archive_url: String,
    #[serde(default, alias = "archiveSize")]
    pub archive_size: u64,
    #[serde(default, alias = "archiveSha256")]
    pub archive_sha256: String,
    #[serde(default, alias = "archiveSignature")]
    pub archive_signature: Option<String>,
    #[serde(default)]
    pub parts: Vec<String>,
}

impl RuntimeManifestPack {
    /// TensorFold publishes an Ed25519 signature over a domain tag and the exact SHA-256 checksum line.
    /// Public key and message format: ashhart/TensorFold v1.4.8, packaging/install.sh.
    pub fn verify_tensorfold_signature(&self) -> bool {
        const PUBLIC_KEY: &str = "f34145a3a6bdfcd5c7357f73055dffdad33d01b0bffe64a16ec786ef89a4906c";
        let Some(signature) = self
            .archive_signature
            .as_deref()
            .and_then(|s| hex::decode(s).ok())
        else {
            return false;
        };
        let Ok(key) = hex::decode(PUBLIC_KEY) else {
            return false;
        };
        let name = self.archive_url.rsplit('/').next().unwrap_or_default();
        let line = format!(
            "tensorfold-native-checksum-v1\n{}  {name}\n",
            self.archive_sha256
        );
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
            .verify(line.as_bytes(), &signature)
            .is_ok()
    }
}

pub fn normalize_arch(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "amd64" | "x64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        _ => "",
    }
}

/// Checks whether optional manifest `(declared_os, declared_arch)` match `(target_os, target_arch)`,
/// returning `(compatible, explicit_both_matched)`.
pub fn target_matches(
    declared_os: Option<&str>,
    declared_arch: Option<&str>,
    target_os: &str,
    target_arch: &str,
) -> (bool, bool) {
    fn non_empty(opt: Option<&str>) -> Option<&str> {
        opt.map(str::trim).filter(|s| !s.is_empty())
    }
    let norm_arch = normalize_arch(target_arch);
    let os_ok = non_empty(declared_os).map(|s| s.eq_ignore_ascii_case(target_os));
    let arch_ok =
        non_empty(declared_arch).map(|s| !norm_arch.is_empty() && normalize_arch(s) == norm_arch);
    (
        os_ok.unwrap_or(true) && arch_ok.unwrap_or(true),
        os_ok == Some(true) && arch_ok == Some(true),
    )
}

/// Candidate directories for a directory-based runtime pack across current
/// (`runtime-packs/<id>`), legacy (`packs/<id>`), and bundled app layouts.
pub fn private_runtime_pack_roots(
    data_dir: &Path,
    exe: Option<&Path>,
    pack_id: &str,
) -> Vec<PathBuf> {
    let mut bases = vec![data_dir.join("runtime-packs"), data_dir.join("packs")];
    if let Some(dir) = exe.and_then(Path::parent) {
        if let Some(parent) = dir.parent() {
            bases.push(parent.join("Resources"));
            bases.push(parent.join("lib/Regents Cloak"));
            bases.push(parent.join("lib/regents-cloak"));
        }
        bases.push(dir.to_owned());
    }
    bases.into_iter().map(|base| base.join(pack_id)).collect()
}

#[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
pub const AZTEC_PACK: &str = "anon_funds_aztec";

#[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
impl RuntimeManifestDoc {
    /// This optional helper has no built-in executable. Its name and digest ship together.
    pub fn aztec_helper_name(&self) -> Option<&str> {
        let pack = self.runtime_packs.iter().find(|p| p.id == AZTEC_PACK)?;
        let matches =
            |os, arch| target_matches(os, arch, std::env::consts::OS, std::env::consts::ARCH).0;
        if !matches(self.target_os.as_deref(), self.target_arch.as_deref())
            || !matches(pack.target_os.as_deref(), pack.target_arch.as_deref())
            || !pack.parts.iter().any(|part| part == "aztec_helper")
        {
            return None;
        }
        let mut pins = self.pins.iter().filter(|p| p.part == "aztec_helper");
        let pin = pins.next()?;
        let name = pin.path.strip_prefix(AZTEC_PACK)?.strip_prefix('/')?;
        (pins.next().is_none()
            && is_valid_sha256_hex(pin.sha256.trim())
            && !name.contains(['/', '\\', ':'])
            && Path::new(name).file_name()?.to_str()? == name
            && name.to_ascii_lowercase().ends_with(".exe") == cfg!(windows))
        .then_some(name)
    }
}

#[cfg(any(not(feature = "swift-production"), feature = "dev-private-funds"))]
/// Cheap discovery only. The confined launcher verifies the binary before starting it.
pub fn locate_aztec_helper_binary(data_dir: &Path) -> Option<PathBuf> {
    let present = |path: &PathBuf| {
        reject_symlink_path(path).is_ok()
            && path
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() != 0)
    };
    if let Some(path) = env_override_binary("CLOAK_AZTEC_HELPER_BIN").filter(present) {
        return Some(path);
    }
    let exe = std::env::current_exe().ok()?;
    let path = locate_bundled_manifest(Some(&exe))?;
    reject_symlink_path(&path).ok()?;
    let manifest: RuntimeManifestDoc =
        read_bounded_json(&path, DEFAULT_JOURNAL_MAX_BYTES).ok()??;
    let name = manifest.aztec_helper_name()?;
    private_runtime_pack_roots(data_dir, Some(&exe), AZTEC_PACK)
        .into_iter()
        .chain([data_dir.join("binaries"), exe.parent()?.to_owned()])
        .map(|root| root.join(name))
        .find(present)
}
