//! Runtime pack manifest parsing, host compatibility matching, and read-only disk inspection.

use super::{
    MAX_PACK_ARCHIVE_BYTES, PackCardMeta, PackDiskStatus, RELEASES_FALLBACK_URL, RuntimePackSpec,
    find_spec, pack_entry_limit,
};
use crate::domains::host_fs_ops::{format_bytes_compact as format_bytes, safe_regular_file_size};
use crate::domains::workspace_agent::execution_guest::manifest::{
    bundled_manifest_has_matching_linux_vm_pack, is_macos_arm64_pin, is_valid_sha256_hex,
    resolve_non_symlink_path, target_matches,
};
use crate::domains::workspace_agent::execution_guest::{
    current_host_has_execution_backend, current_host_supports_isolated_checks,
    static_linux_vm_pack_availability,
};
use cloak_core::app_platform::{DEFAULT_JOURNAL_MAX_BYTES, read_bounded_json};
use cloak_core::integration_kit::IntegrationHttp;
use cloak_core::sidecar_integrity::{locate_bundled_manifest, verify_sidecar_against_manifest};
use cloak_core::storage::reject_symlink_path;
use serde::Deserialize;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct RuntimeManifestDoc {
    #[serde(default, alias = "targetOs")]
    pub(super) target_os: Option<String>,
    #[serde(default, alias = "targetArch")]
    pub(super) target_arch: Option<String>,
    #[serde(default)]
    pub(super) pins: Vec<RuntimeManifestPin>,
    #[serde(default, alias = "runtimePacks")]
    pub(super) runtime_packs: Vec<RuntimeManifestPack>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RuntimeManifestPin {
    pub(super) part: String,
    pub(super) path: String,
    pub(super) sha256: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RuntimeManifestPack {
    pub(super) id: String,
    #[serde(default, alias = "targetOs")]
    pub(super) target_os: Option<String>,
    #[serde(default, alias = "targetArch")]
    pub(super) target_arch: Option<String>,
    #[serde(default, alias = "archiveUrl")]
    pub(super) archive_url: String,
    #[serde(default, alias = "archiveSize")]
    pub(super) archive_size: u64,
    #[serde(default, alias = "archiveSha256")]
    pub(super) archive_sha256: String,
    #[serde(default)]
    pub(super) parts: Vec<String>,
}

pub(super) struct PackDiskScan {
    pub(super) total_parts: usize,
    pub(super) present_files: Vec<(PathBuf, u64, Option<String>)>,
    pub(super) total_bytes: u64,
    pub(super) mismatched_kernel_name: bool,
}

pub fn pack_supported_on_host(pack_id: &str) -> bool {
    pack_id != "linux_vm"
        || current_host_supports_isolated_checks()
        || (current_host_has_execution_backend() && bundled_manifest_has_matching_linux_vm_pack())
}

pub fn is_safe_rel_path(rel: &str) -> bool {
    let p = Path::new(rel);
    !rel.trim().is_empty()
        && !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

pub(super) fn is_directory_pack(id: &str) -> bool {
    matches!(
        id,
        "orbio_incognito"
            | "anon_funds_ppv2"
            | "anon_funds_zcash"
            | "anon_funds_aztec"
            | "anon_funds_seal"
            | "anon_funds_zama"
            | "mlx_serve"
    )
}

fn default_pack_parts(id: &str) -> &'static [(&'static str, &'static str)] {
    match id {
        "vmlx" => &[
            ("vmlx_worker", "worker/cloak-worker-vmlx"),
            (
                "vmlx_metallib",
                "worker/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib",
            ),
        ],
        "linux_vm" => {
            let caps = cloak_platform::PlatformCapabilities::current();
            if caps.is_linux() && caps.host_arch == cloak_platform::HostArch::X86_64 {
                &[("kernel", "guest/vmlinux"), ("initrd", "guest/initrd.gz")]
            } else {
                &[("kernel", "guest/Image"), ("initrd", "guest/initrd.gz")]
            }
        }
        "orbio_incognito" => &[
            ("orbio_node", "orbio_incognito/node"),
            ("orbio_worker", "orbio_incognito/worker/src/worker.mjs"),
        ],
        "anon_funds_ppv2" => &[
            ("ppv2_node", "anon_funds_ppv2/node"),
            ("ppv2_worker", "anon_funds_ppv2/worker/src/worker.mjs"),
        ],
        "anon_funds_zcash" => &[("zcash_wallet", "anon_funds_zcash/cloak-zcash-wallet")],
        "anon_funds_aztec" => &[
            ("aztec_helper", "anon_funds_aztec/cloak-aztec-helper"),
            ("aztec_prover", "anon_funds_aztec/bb"),
            ("aztec_crs", "anon_funds_aztec/crs/bn254_g1_compressed.dat"),
        ],
        "anon_funds_zama" => &[
            ("zama_node", "anon_funds_zama/node"),
            ("zama_worker", "anon_funds_zama/worker/src/worker.mjs"),
        ],
        "anon_funds_seal" => {
            if cloak_platform::PlatformCapabilities::current().is_windows() {
                &[("seal_cli", "anon_funds_seal/seal.exe")]
            } else {
                &[("seal_cli", "anon_funds_seal/seal")]
            }
        }
        _ => &[],
    }
}

fn private_runtime_pack_parts(pack_id: &str) -> Option<(String, Option<&'static str>)> {
    let (binary, worker) = match pack_id {
        "anon_funds_ppv2" | "anon_funds_zama" => ("node", Some("worker/src/worker.mjs")),
        "anon_funds_zcash" => ("cloak-zcash-wallet", None),
        "anon_funds_aztec" => ("cloak-aztec-helper", None),
        "anon_funds_seal" => ("seal", None),
        _ => return None,
    };
    Some((format!("{binary}{}", std::env::consts::EXE_SUFFIX), worker))
}

/// Candidate directories for a directory-based runtime pack across current
/// (`runtime-packs/<id>`), legacy (`packs/<id>`), and bundled app layouts.
fn private_runtime_pack_roots(data_dir: &Path, exe: Option<&Path>, pack_id: &str) -> Vec<PathBuf> {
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

/// Selects the single highest-precedence installation root whose required files
/// exist as non-empty regular non-symlink files (cheap metadata check, no hashing).
pub(crate) fn select_private_runtime_pack_root(
    data_dir: &Path,
    exe: Option<&Path>,
    pack_id: &str,
) -> Option<PathBuf> {
    let (binary, worker) = private_runtime_pack_parts(pack_id)?;
    private_runtime_pack_roots(data_dir, exe, pack_id)
        .into_iter()
        .find(|root| {
            let present =
                |name: &str| safe_regular_file_size(&root.join(name)).is_some_and(|len| len > 0);
            present(&binary) && worker.is_none_or(present)
        })
}

impl crate::DesktopService {
    /// Verify the single active installation root (same candidate chosen at launch)
    /// against the bundled SHA-256 manifest pins.
    pub fn verify_private_runtime_pack(&self, pack_id: &str) -> bool {
        let exe = std::env::current_exe().ok();
        let Some(manifest) = locate_bundled_manifest(exe.as_deref()) else {
            return false;
        };
        let Some((binary, worker)) = private_runtime_pack_parts(pack_id) else {
            return false;
        };
        let Some(root) =
            select_private_runtime_pack_root(&self.data_dir(), exe.as_deref(), pack_id)
        else {
            return false;
        };
        let verified = |name: &str| {
            let path = root.join(name);
            safe_regular_file_size(&path).is_some_and(|len| len > 0)
                && verify_sidecar_against_manifest(&path, &manifest).is_ok()
        };
        verified(&binary) && worker.is_none_or(verified)
    }
}

pub(super) fn load_runtime_manifest_readonly(
    data_dir: &Path,
) -> Option<(PathBuf, RuntimeManifestDoc)> {
    let path = match locate_bundled_manifest(std::env::current_exe().ok().as_deref()) {
        Some(raw) => resolve_non_symlink_path(&raw).ok()?,
        #[cfg(debug_assertions)]
        None => {
            let dev = data_dir.join("manifest.json");
            reject_symlink_path(&dev).ok()?;
            dev
        }
        #[cfg(not(debug_assertions))]
        None => {
            let _ = data_dir;
            return None;
        }
    };
    let doc = read_bounded_json(&path, DEFAULT_JOURNAL_MAX_BYTES).ok()??;
    Some((path, doc))
}

pub(super) fn perm_denied(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, e.to_string())
}

pub(super) fn walk_pack_tree(root: &Path, pack_id: &str, strict_symlinks: bool) -> io::Result<u64> {
    reject_symlink_path(root).map_err(perm_denied)?;
    if !root.is_dir() {
        return Ok(0);
    }
    let (mut total, mut visited, mut stack) = (0u64, 0usize, vec![root.to_path_buf()]);
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            if strict_symlinks {
                return Err(io::Error::other("could not read extracted pack directory"));
            }
            continue;
        };
        for entry in rd {
            visited += 1;
            if visited > pack_entry_limit(pack_id) {
                return if strict_symlinks {
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "extracted pack exceeded file entry safety limit",
                    ))
                } else {
                    Ok(total)
                };
            }
            let file = entry.and_then(|entry| {
                let path = entry.path();
                fs::symlink_metadata(&path).map(|meta| (path, meta))
            });
            let (path, meta) = match file {
                Ok(pair) => pair,
                Err(e) if strict_symlinks => return Err(e),
                Err(_) => continue,
            };
            if meta.file_type().is_symlink() {
                if strict_symlinks {
                    return Err(perm_denied("extracted archive contained a symlink"));
                }
                continue;
            }
            if meta.file_type().is_dir() {
                stack.push(path);
            } else if meta.file_type().is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Ok(total)
}

fn linux_vm_manifest_target_matches(
    doc: &RuntimeManifestDoc,
    pack: Option<&RuntimeManifestPack>,
) -> bool {
    if !current_host_has_execution_backend() {
        return false;
    }
    let caps = cloak_platform::PlatformCapabilities::current();
    let (os, arch) = (caps.runtime_pack_os, caps.runtime_pack_arch);
    let (root_os, root_arch) = (doc.target_os.as_deref(), doc.target_arch.as_deref());
    let (root_compat, root_explicit) = target_matches(root_os, root_arch, os, arch);
    if !root_compat {
        return false;
    }
    let (pack_compat, pack_explicit) = match pack {
        Some(p) => target_matches(
            p.target_os.as_deref().or(root_os),
            p.target_arch.as_deref().or(root_arch),
            os,
            arch,
        ),
        None => (true, false),
    };
    pack_compat && (current_host_supports_isolated_checks() || root_explicit || pack_explicit)
}

fn is_incompatible_macos_arm64_pin(sha_lower: &str) -> bool {
    cloak_platform::PlatformCapabilities::current().host_arch == cloak_platform::HostArch::X86_64
        && is_macos_arm64_pin(sha_lower)
}

fn resolve_pack_part_specs(
    pack_id: &str,
    manifest: Option<&RuntimeManifestDoc>,
) -> Vec<(String, String, Option<String>)> {
    let defaults = default_pack_parts(pack_id);
    let entry = manifest.and_then(|doc| doc.runtime_packs.iter().find(|p| p.id == pack_id));
    if let Some(doc) = manifest
        && (pack_id != "linux_vm" || linux_vm_manifest_target_matches(doc, entry))
    {
        let names: Vec<_> = match entry.filter(|p| !p.parts.is_empty()) {
            Some(p) => p.parts.iter().map(String::as_str).collect(),
            None => defaults.iter().map(|&(name, _)| name).collect(),
        };
        let pins = names.into_iter().map(|name| {
            let pin = doc
                .pins
                .iter()
                .find(|p| p.part == name && is_safe_rel_path(&p.path))?;
            let sha = is_valid_sha256_hex(&pin.sha256)
                .then(|| pin.sha256.trim().to_ascii_lowercase())
                .filter(|s| pack_id != "linux_vm" || !is_incompatible_macos_arm64_pin(s));
            Some((pin.part.clone(), pin.path.clone(), sha))
        });
        if let Some(parts) = pins.collect::<Option<Vec<_>>>() {
            return parts;
        }
    }
    defaults
        .iter()
        .map(|&(part, rel)| (part.to_owned(), rel.to_owned(), None))
        .collect()
}

fn pack_root(data_dir: &Path, pack_id: &str) -> PathBuf {
    let root = if is_directory_pack(pack_id) {
        "runtime-packs"
    } else {
        "runtimes"
    };
    data_dir.join(root)
}

pub(super) fn removable_pack_paths(
    data_dir: &Path,
    id: &str,
    doc: Option<&RuntimeManifestDoc>,
) -> Vec<PathBuf> {
    let root = pack_root(data_dir, id);
    if is_directory_pack(id) {
        return vec![root.join(id)];
    }
    let mut paths: Vec<_> = resolve_pack_part_specs(id, doc)
        .into_iter()
        .filter(|(_, rel, _)| is_safe_rel_path(rel))
        .map(|(_, rel, _)| root.join(rel))
        .collect();
    if id == "linux_vm" {
        for rel in ["guest/Image", "guest/vmlinux", "guest/initrd.gz"] {
            let path = root.join(rel);
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

fn locate_existing_part_file(
    data_dir: &Path,
    bundle_dir: Option<&Path>,
    pack_id: &str,
    rel_path: &str,
) -> Option<(PathBuf, u64)> {
    if !is_safe_rel_path(rel_path) {
        return None;
    }
    if let Some(bundled) = bundle_dir.map(|d| d.join(rel_path))
        && let Some(sz) = safe_regular_file_size(&bundled)
    {
        return Some((bundled, sz));
    }
    let installed = pack_root(data_dir, pack_id).join(rel_path);
    safe_regular_file_size(&installed).map(|sz| (installed, sz))
}

pub(super) fn scan_pack_disk_parts(
    data_dir: &Path,
    pack_id: &str,
    manifest_pair: Option<&(PathBuf, RuntimeManifestDoc)>,
) -> PackDiskScan {
    let bundle_dir = manifest_pair
        .and_then(|(p, _)| p.parent())
        .filter(|d| *d != data_dir);
    let exe = std::env::current_exe().ok();
    // A partial install must never borrow a missing worker from another copy.
    let private_root = private_runtime_pack_parts(pack_id).map(|_| {
        select_private_runtime_pack_root(data_dir, exe.as_deref(), pack_id)
            .unwrap_or_else(|| pack_root(data_dir, pack_id).join(pack_id))
    });
    let private_base = private_root.as_deref().and_then(Path::parent);
    let parts = resolve_pack_part_specs(pack_id, manifest_pair.map(|(_, m)| m));
    let total_parts = parts.len();
    let mut mismatched_kernel_name = false;
    let locate = |rel: &str| {
        if let Some(base) = private_base {
            is_safe_rel_path(rel)
                .then(|| base.join(rel))
                .and_then(|p| safe_regular_file_size(&p).map(|sz| (p, sz)))
        } else {
            locate_existing_part_file(data_dir, bundle_dir, pack_id, rel)
        }
    };
    let mut present_files = Vec::with_capacity(total_parts);
    for (part, rel, sha) in parts {
        if let Some((path, sz)) = locate(&rel) {
            present_files.push((path, sz, sha));
        } else if pack_id == "linux_vm" && part == "kernel" {
            let alt = match rel.as_str() {
                "guest/vmlinux" => "guest/Image",
                "guest/Image" => "guest/vmlinux",
                _ => continue,
            };
            if let Some((path, sz)) = locate(alt) {
                mismatched_kernel_name |= sha.is_some();
                present_files.push((path, sz, None));
            }
        }
    }
    let dir_bytes = if is_directory_pack(pack_id) {
        let dir = private_root.unwrap_or_else(|| data_dir.join("runtime-packs").join(pack_id));
        walk_pack_tree(&dir, pack_id, false).unwrap_or(0)
    } else {
        0
    };
    let part_bytes: u64 = present_files.iter().map(|(_, sz, _)| *sz).sum();
    PackDiskScan {
        total_parts,
        present_files,
        total_bytes: part_bytes.max(dir_bytes),
        mismatched_kernel_name,
    }
}

pub(super) fn inspect_pack(
    data_dir: &Path,
    id: &str,
    manifest: Option<&(PathBuf, RuntimeManifestDoc)>,
) -> (PackDiskStatus, PackCardMeta) {
    let scan = scan_pack_disk_parts(data_dir, id, manifest);
    let doc = manifest.map(|(_, doc)| doc);
    let status = if scan.total_parts > 0 && scan.present_files.len() == scan.total_parts {
        PackDiskStatus::InstalledUnverified {
            bytes_on_disk: scan.total_bytes,
        }
    } else {
        let unpublished = find_spec(id).is_some_and(|pack| published_archive(pack, doc).is_err());
        if removable_pack_paths(data_dir, id, doc).iter().any(|path| {
            reject_symlink_path(path).is_ok()
                && if is_directory_pack(id) {
                    path.is_dir()
                } else {
                    path.is_file()
                }
        }) {
            PackDiskStatus::InstalledNeedsReinstall {
                bytes_on_disk: scan.total_bytes,
                reason: "Some pack files are missing. Use Remove to clean up.".into(),
                unpublished,
            }
        } else if unpublished {
            PackDiskStatus::Unpublished
        } else {
            PackDiskStatus::NotInstalled
        }
    };
    let source_url = doc
        .and_then(|doc| {
            doc.runtime_packs
                .iter()
                .find(|p| p.id == id)
                .filter(|p| id != "linux_vm" || linux_vm_manifest_target_matches(doc, Some(p)))
        })
        .map(|p| p.archive_url.trim())
        .filter(|u| !u.is_empty())
        .unwrap_or(RELEASES_FALLBACK_URL);
    let meta = PackCardMeta {
        installed_files: scan.present_files.len(),
        total_files: scan.total_parts,
        source_url: source_url.to_owned(),
    };
    (status, meta)
}

pub(super) fn validate_pack_https_url(raw: &str, title: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(format!(
            "Refused download URL for '{title}': invalid characters."
        ));
    }
    let url = IntegrationHttp::validate_https_url(trimmed, false)
        .map_err(|why| format!("Refused download URL for '{title}': {why}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!(
            "Refused download URL for '{title}': embedded credentials."
        ));
    }
    let host_low = url
        .host_str()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host_low
        .split('.')
        .all(|part| match part.strip_prefix("0x") {
            Some(hex) => hex.bytes().all(|b| b.is_ascii_hexdigit()),
            None => part.bytes().all(|b| b.is_ascii_digit()),
        })
    {
        return Err(format!(
            "Refused download URL for '{title}': use standard dotted decimal IPv4 notation."
        ));
    }
    Ok(())
}

pub(super) fn published_archive(
    pack: RuntimePackSpec,
    manifest: Option<&RuntimeManifestDoc>,
) -> Result<(&RuntimeManifestPack, Vec<RuntimeManifestPin>), String> {
    let title = pack.title;
    let doc = manifest.ok_or_else(|| {
        format!(
            "No signed runtime manifest (`manifest.json`) is configured in this build to \
             download '{title}'."
        )
    })?;
    if pack.id == "linux_vm" && !pack_supported_on_host(pack.id) {
        return Err(static_linux_vm_pack_availability()
            .unavailable_message()
            .unwrap_or_else(|| {
                format!("Refused downloading '{title}': unsupported on this host.")
            }));
    }
    let mpack = doc
        .runtime_packs
        .iter()
        .find(|p| p.id == pack.id)
        .ok_or_else(|| {
            format!(
                "Release archive URL and pinned SHA-256 digest for '{title}' are not configured \
                 in this build's manifest yet."
            )
        })?;
    if pack.id == "linux_vm" && !linux_vm_manifest_target_matches(doc, Some(mpack)) {
        return Err(format!(
            "Refused downloading '{title}': manifest entry does not explicitly match {}/{}.",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    }
    let archive_url = mpack.archive_url.trim();
    let expected_archive_sha = mpack.archive_sha256.trim().to_ascii_lowercase();
    validate_pack_https_url(archive_url, title)?;
    if !is_valid_sha256_hex(&expected_archive_sha) {
        return Err(format!(
            "Refused installing '{title}': manifest archive SHA-256 digest must be 64 hex chars."
        ));
    }
    if mpack.archive_size > MAX_PACK_ARCHIVE_BYTES {
        return Err(format!(
            "Refused installing '{title}': manifest archive size exceeds {} safety cap.",
            format_bytes(MAX_PACK_ARCHIVE_BYTES)
        ));
    }
    let required_pins: Vec<RuntimeManifestPin> = mpack
        .parts
        .iter()
        .filter_map(|part| {
            doc.pins
                .iter()
                .find(|pin| {
                    pin.part == *part
                        && is_safe_rel_path(&pin.path)
                        && is_valid_sha256_hex(&pin.sha256)
                })
                .cloned()
        })
        .collect();
    if mpack.parts.is_empty() || required_pins.len() != mpack.parts.len() {
        return Err(format!(
            "Refused installing '{title}': manifest is missing valid SHA-256 pins for one or \
             more pack files."
        ));
    }
    if pack.id == "linux_vm"
        && required_pins
            .iter()
            .any(|p| is_incompatible_macos_arm64_pin(&p.sha256.trim().to_ascii_lowercase()))
    {
        return Err(format!(
            "Refused downloading '{title}': manifest pins match the macOS arm64 guest image, \
             not {}.",
            std::env::consts::ARCH
        ));
    }
    Ok((mpack, required_pins))
}
