//! Manifest pin resolution, architecture matching, and strict sidecar verification for the
//! execution-only networkless Linux guest across macOS, Linux, and Windows.

use cloak_core::app_platform::{DEFAULT_JOURNAL_MAX_BYTES, read_bounded_json};
use cloak_core::sidecar_integrity::{
    locate_bundled_manifest, verify_sidecar_against_manifest, verify_sidecar_before_spawn,
};
use cloak_core::storage;
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use super::{
    GuestPackPins, PINNED_BASE_INITRD_SHA256, PINNED_KERNEL_SHA256, PINNED_SERVICE_SHA256,
};

#[derive(Default, Deserialize)]
pub struct ExecutionManifestDoc {
    #[serde(default, alias = "targetOs")]
    pub target_os: Option<String>,
    #[serde(default, alias = "targetArch")]
    pub target_arch: Option<String>,
    #[serde(default)]
    pub pins: Vec<ExecutionManifestPin>,
    #[serde(default, alias = "runtimePacks")]
    pub runtime_packs: Vec<ExecutionManifestPack>,
}

#[derive(Deserialize)]
pub struct ExecutionManifestPin {
    pub part: String,
    pub path: String,
    pub sha256: String,
}

#[derive(Deserialize)]
pub struct ExecutionManifestPack {
    pub id: String,
    #[serde(default, alias = "targetOs")]
    pub target_os: Option<String>,
    #[serde(default, alias = "targetArch")]
    pub target_arch: Option<String>,
    #[serde(default, alias = "archiveUrl")]
    pub archive_url: String,
    #[serde(default, alias = "archiveSha256")]
    pub archive_sha256: String,
    #[serde(default)]
    pub parts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedManifestGuestPins {
    pub manifest_path: PathBuf,
    pub kernel_rel_path: String,
    pub initrd_rel_path: String,
    pub service_rel_path: String,
    pub pins: GuestPackPins,
    pub has_published_pack_archive: bool,
}

pub fn is_valid_sha256_hex(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_safe_rel_path(rel: &str) -> bool {
    let path = Path::new(rel);
    !rel.trim().is_empty()
        && !rel.contains('\0')
        && !path.is_absolute()
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Lexically resolves `.`/`..` in bundle paths while rejecting symlinks before each `..` pop.
pub fn resolve_non_symlink_path(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("empty path".into());
    }
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                clean.push(comp.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                storage::reject_symlink_path(&clean).map_err(|e| e.to_string())?;
                let is_real_dir = std::fs::symlink_metadata(&clean)
                    .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_dir());
                if !is_real_dir || !clean.pop() {
                    return Err(format!(
                        "refusing parent traversal across non-directory or symlink: {}",
                        path.display()
                    ));
                }
            }
        }
    }
    storage::reject_symlink_path(&clean).map_err(|e| e.to_string())?;
    Ok(clean)
}

pub fn normalize_arch(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "amd64" | "x64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        _ => "",
    }
}

pub fn expected_service_binary_name(arch: &str) -> Option<&'static str> {
    match normalize_arch(arch) {
        "x86_64" => Some("cloak-check-linux-amd64"),
        "aarch64" => Some("cloak-check-linux-arm64"),
        _ => None,
    }
}

pub fn default_kernel_file_name(os: &str, arch: &str) -> &'static str {
    if os.eq_ignore_ascii_case("linux") && normalize_arch(arch) == "x86_64" {
        "vmlinux"
    } else {
        "Image"
    }
}

pub fn is_macos_arm64_pin(sha_lower: &str) -> bool {
    matches!(
        sha_lower,
        PINNED_KERNEL_SHA256 | PINNED_BASE_INITRD_SHA256 | PINNED_SERVICE_SHA256
    )
}

fn basename_lower(rel: &str) -> String {
    rel.rsplit(['/', '\\'])
        .next()
        .unwrap_or(rel)
        .to_ascii_lowercase()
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

fn parse_manifest_guest_pins(
    doc: &ExecutionManifestDoc,
    manifest_path: PathBuf,
    target_os: &str,
    target_arch: &str,
) -> Option<ResolvedManifestGuestPins> {
    let norm_arch = normalize_arch(target_arch);
    let service_name = expected_service_binary_name(norm_arch)?;
    let (root_compat, root_explicit) = target_matches(
        doc.target_os.as_deref(),
        doc.target_arch.as_deref(),
        target_os,
        norm_arch,
    );
    if !root_compat {
        return None;
    }

    let is_macos_arm64 = target_os.eq_ignore_ascii_case("macos") && norm_arch == "aarch64";
    let (mut pack_explicit, mut has_published_pack_archive) = (false, false);
    if let Some(pack) = doc.runtime_packs.iter().find(|p| p.id == "linux_vm") {
        let (compat, explicit) = target_matches(
            pack.target_os.as_deref().or(doc.target_os.as_deref()),
            pack.target_arch.as_deref().or(doc.target_arch.as_deref()),
            target_os,
            norm_arch,
        );
        if !compat {
            return None;
        }
        pack_explicit = explicit;
        let url = pack.archive_url.trim();
        let valid_url = url.starts_with("https://")
            && url.len() > 8
            && !url.bytes().any(|b| b <= 0x20 || b == 0x7F);
        has_published_pack_archive = (explicit || is_macos_arm64)
            && ["kernel", "initrd"]
                .iter()
                .all(|part| pack.parts.iter().any(|p| p == part))
            && valid_url
            && is_valid_sha256_hex(&pack.archive_sha256);
    }

    let find_valid = |pred: &dyn Fn(&ExecutionManifestPin) -> bool| {
        doc.pins
            .iter()
            .find(|p| is_safe_rel_path(&p.path) && is_valid_sha256_hex(&p.sha256) && pred(p))
            .map(|p| (p.path.as_str(), p.sha256.trim().to_ascii_lowercase()))
    };
    let (kernel_rel, kernel_sha) = find_valid(&|p| p.part == "kernel")?;
    let (initrd_rel, initrd_sha) = find_valid(&|p| p.part == "initrd")?;
    let (service_rel, service_sha) = find_valid(&|p| p.part == "check_service")
        .filter(|(rel, _)| {
            let base = basename_lower(rel);
            let is_arm = base.contains("arm64") || base.contains("aarch64");
            let is_x64 = base.contains("amd64") || base.contains("x86_64") || base.contains("x64");
            if is_arm {
                norm_arch == "aarch64"
            } else if is_x64 {
                norm_arch == "x86_64"
            } else {
                true
            }
        })
        .or_else(|| find_valid(&|p| basename_lower(&p.path) == service_name))?;
    let notebook_sha = find_valid(&|p| p.part == "notebook")
        .map(|(_, sha)| sha)
        .unwrap_or_default();

    if (!is_macos_arm64 && !(root_explicit || pack_explicit))
        || (norm_arch == "x86_64"
            && [&kernel_sha, &initrd_sha, &service_sha]
                .into_iter()
                .any(|s| is_macos_arm64_pin(s)))
    {
        return None;
    }

    Some(ResolvedManifestGuestPins {
        manifest_path,
        kernel_rel_path: kernel_rel.to_owned(),
        initrd_rel_path: initrd_rel.to_owned(),
        service_rel_path: service_rel.to_owned(),
        pins: GuestPackPins {
            kernel_sha256: kernel_sha,
            base_initrd_sha256: initrd_sha,
            service_sha256: service_sha,
            notebook_sha256: notebook_sha,
        },
        has_published_pack_archive,
    })
}

fn read_manifest_if_safe(path: &Path) -> Option<ExecutionManifestDoc> {
    storage::reject_symlink_path(path).ok()?;
    read_bounded_json(path, DEFAULT_JOURNAL_MAX_BYTES)
        .ok()
        .flatten()
}

fn load_bundled_manifest_doc() -> Option<Option<(PathBuf, ExecutionManifestDoc)>> {
    let raw = locate_bundled_manifest(std::env::current_exe().ok().as_deref())?;
    Some(
        resolve_non_symlink_path(&raw)
            .ok()
            .and_then(|clean| read_manifest_if_safe(&clean).map(|doc| (clean, doc))),
    )
}

pub fn bundled_manifest_has_matching_linux_vm_pack() -> bool {
    static CACHED: OnceLock<bool> = OnceLock::new();
    *CACHED.get_or_init(|| {
        let Some(Some((path, doc))) = load_bundled_manifest_doc() else {
            return false;
        };
        parse_manifest_guest_pins(&doc, path, std::env::consts::OS, std::env::consts::ARCH)
            .is_some_and(|r| r.has_published_pack_archive)
    })
}

pub fn validate_kernel_magic(bytes: &[u8], target_arch: &str) -> Result<(), String> {
    match normalize_arch(target_arch) {
        "x86_64" if bytes.len() < 20 => {
            Err("Linux x86_64 kernel image is truncated. No command ran.".into())
        }
        "x86_64"
            if &bytes[..4] != b"\x7fELF"
                || bytes[4] != 2
                || bytes[5] != 1
                || u16::from_le_bytes([bytes[18], bytes[19]]) != 0x003E =>
        {
            Err("Expected an uncompressed x86_64 ELF Linux kernel (vmlinux), not a compressed \
                 bzImage or arm64 Image. No command ran."
                .into())
        }
        "aarch64" if bytes.len() < 64 || &bytes[56..60] != b"ARMd" => {
            Err("Expected an uncompressed aarch64 Linux kernel (Image with ARMd header). No command ran.".into())
        }
        "x86_64" | "aarch64" => Ok(()),
        _ => Err(format!(
            "Unsupported guest architecture '{target_arch}'. No command ran."
        )),
    }
}

pub fn verify_helper_binary_strict(
    helper: &Path,
    manifest_path: &Path,
    label: &str,
) -> Result<(), String> {
    storage::reject_symlink_path(helper)
        .map_err(|e| format!("Refused symlinked {label}: {e}. No command ran."))?;
    storage::reject_symlink_path(manifest_path)
        .map_err(|e| format!("Refused symlinked manifest while checking {label}: {e}."))?;
    verify_sidecar_against_manifest(helper, manifest_path)
        .map_err(|e| format!("{label} failed manifest SHA-256 verification: {e}."))?;
    verify_sidecar_before_spawn(helper)
        .map_err(|e| format!("{label} failed integrity verification: {e}."))
}

#[cfg(any(
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    all(target_os = "windows", target_arch = "x86_64"),
))]
pub(super) fn load_manifest_guest_pins(
    data_dir: &Path,
    target_os: &str,
    target_arch: &str,
) -> Option<ResolvedManifestGuestPins> {
    match load_bundled_manifest_doc() {
        Some(Some((path, doc))) => parse_manifest_guest_pins(&doc, path, target_os, target_arch),
        Some(None) => None,
        None if cfg!(debug_assertions) => {
            let dev_path = data_dir.join("manifest.json");
            parse_manifest_guest_pins(
                &read_manifest_if_safe(&dev_path)?,
                dev_path,
                target_os,
                target_arch,
            )
        }
        None => None,
    }
}
