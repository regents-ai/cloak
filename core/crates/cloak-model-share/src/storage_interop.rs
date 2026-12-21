//! Wave B2 local storage interop (`B4` native `--hf-cache` export + `B5` zero-copy CoW
//! cross-seeding scanner and isolated ingest).
//!
//! Security boundary (`D10` external writable cache isolation):
//! - NEVER creates symlinks or hard-links between Cloak's committed `model-share/payloads/`
//!   and external writable model caches (`~/.cache/huggingface/hub`, Ollama, LM Studio,
//!   llama.cpp, ComfyUI, ModelScope, NAS).
//! - Uses OS Copy-on-Write clones (`clonefile` on macOS APFS, `FICLONE` on Linux Btrfs/XFS)
//!   so zero extra physical disk blocks are consumed while giving Cloak and external tools
//!   completely independent inodes. Falls back to atomic temp-file copy + rename on filesystems
//!   without CoW support (ext4, exFAT, NTFS, SMB).
//! - NEVER auto-scans personal folders (`~/Documents`, `~/Downloads`) on macOS.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use cloak_core::storage::{
    create_new_owner_only_file, make_owner_only_dir, write_owner_only_atomically,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::bencode::validate_safe_relative_path;
use crate::contracts::is_permissive_spdx_for_seeding;
use crate::coordinator::ModelDistributionCoordinator;
use crate::openface::{
    OpenFaceCatalogEntry, OpenFaceError, OpenFaceVerifiedPackage, PackingProfile,
    audit_openface_entry_for_transport, build_verified_package_with_includes,
    canonical_subset_name, is_runnable_gguf_weight_path, pack_openface_hybrid_files_with_profile,
};
use crate::orgs::{is_official_org, typosquat_target};
use crate::snapshot::load_verified_snapshot_entries;

/// Minimum byte size for a matched file to anchor a repository match on its own (1 MiB).
/// Smaller metadata/config/LICENSE files attach in Pass 2 only when co-located with an anchor.
pub const DEFAULT_MIN_ANCHOR_BYTES: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CowTransferMode {
    ApfsClonefile,
    LinuxFiclone,
    AtomicCopy,
}

fn is_hex_lower(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn open_regular_nofollow(path: &Path) -> Result<File, OpenFaceError> {
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|e| {
                if e.raw_os_error() == Some(libc::ELOOP) {
                    OpenFaceError::VerificationFailed(format!(
                        "refusing symlinked file '{}'",
                        path.display()
                    ))
                } else {
                    OpenFaceError::Io(e.to_string())
                }
            })?
    };
    #[cfg(not(unix))]
    let file = {
        let meta = fs::symlink_metadata(path).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(OpenFaceError::VerificationFailed(format!(
                "refusing non-regular or symlinked file '{}'",
                path.display()
            )));
        }
        File::open(path).map_err(|e| OpenFaceError::Io(e.to_string()))?
    };
    let meta = file.metadata().map_err(|e| OpenFaceError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(OpenFaceError::VerificationFailed(format!(
            "refusing non-regular file '{}'",
            path.display()
        )));
    }
    Ok(file)
}

fn sha256_regular_file(path: &Path) -> Result<(String, u64), OpenFaceError> {
    let mut f = open_regular_nofollow(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((hex::encode(hasher.finalize()), total))
}

#[cfg(unix)]
fn set_file_mode(path: &Path, mode: u32) -> Result<(), OpenFaceError> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| OpenFaceError::Io(e.to_string()))
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path, _mode: u32) -> Result<(), OpenFaceError> {
    Ok(())
}

/// Attempts an OS Copy-on-Write clone (`clonefile` on macOS APFS, `FICLONE` on Linux Btrfs/XFS)
/// from `src` into fresh sibling path `tmp`, leaving `tmp` on disk on `Ok(Some(mode))`.
fn try_os_cow_clone(src: &Path, tmp: &Path) -> Result<Option<CowTransferMode>, OpenFaceError> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt as _;
        const CLONE_NOFOLLOW: u32 = 0x0001; // <sys/clonefile.h>
        if let (Ok(c_src), Ok(c_tmp)) = (
            CString::new(src.as_os_str().as_bytes()),
            CString::new(tmp.as_os_str().as_bytes()),
        ) {
            let rc = unsafe { libc::clonefile(c_src.as_ptr(), c_tmp.as_ptr(), CLONE_NOFOLLOW) };
            if rc == 0 {
                let tmp_meta = fs::symlink_metadata(tmp).map_err(|e| {
                    let _ = fs::remove_file(tmp);
                    OpenFaceError::Io(e.to_string())
                })?;
                if tmp_meta.file_type().is_symlink() || !tmp_meta.is_file() {
                    let _ = fs::remove_file(tmp);
                    return Err(OpenFaceError::VerificationFailed(format!(
                        "refusing symlinked or non-regular clone source '{}'",
                        src.display()
                    )));
                }
                return Ok(Some(CowTransferMode::ApfsClonefile));
            }
            let _ = fs::remove_file(tmp);
        }
        Ok(None)
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd as _;
        const FICLONE: libc::Ioctl = 0x4004_9409 as libc::Ioctl;
        if let (Ok(in_file), Ok(out_file)) = (open_regular_nofollow(src), File::create(tmp)) {
            let _ = set_file_mode(tmp, 0o600);
            let rc = unsafe { libc::ioctl(out_file.as_raw_fd(), FICLONE, in_file.as_raw_fd()) };
            drop(out_file);
            drop(in_file);
            if rc == 0 {
                return Ok(Some(CowTransferMode::LinuxFiclone));
            }
            let _ = fs::remove_file(tmp);
        }
        Ok(None)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (src, tmp);
        Ok(None)
    }
}

/// Copies `src` to `dst` with an independent inode (never a symlink or hard-link to `src`):
/// attempts OS CoW clone (`clonefile` on macOS APFS, `FICLONE` on Linux Btrfs/XFS) into a
/// sibling temp file followed by atomic rename, falling back to streaming atomic copy.
pub fn cow_clone_or_atomic_copy(
    src: &Path,
    dst: &Path,
    final_mode: u32,
) -> Result<CowTransferMode, OpenFaceError> {
    let src_meta = fs::symlink_metadata(src).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    if src_meta.file_type().is_symlink() || !src_meta.is_file() {
        return Err(OpenFaceError::VerificationFailed(format!(
            "refusing to clone symlink or non-regular source '{}'",
            src.display()
        )));
    }
    if let Ok(dst_meta) = fs::symlink_metadata(dst)
        && dst_meta.file_type().is_symlink()
    {
        return Err(OpenFaceError::VerificationFailed(format!(
            "refusing to overwrite symlink destination '{}'",
            dst.display()
        )));
    }
    let parent = dst.parent().ok_or_else(|| OpenFaceError::Io("destination lacks parent directory".into()))?;
    fs::create_dir_all(parent).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let tmp = parent.join(format!(".cloak-cow-{}", Uuid::new_v4().simple()));

    if let Some(mode) = try_os_cow_clone(src, &tmp)? {
        if let Err(e) = set_file_mode(&tmp, final_mode)
            .and_then(|()| fs::rename(&tmp, dst).map_err(|err| OpenFaceError::Io(err.to_string())))
        {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        return Ok(mode);
    }

    // Atomic temp-file streaming copy fallback (ext4, exFAT, NTFS, SMB, cross-volume).
    let copy_res = (|| -> Result<(), OpenFaceError> {
        let mut reader = open_regular_nofollow(src)?;
        let mut writer = File::create(&tmp).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        set_file_mode(&tmp, 0o600)?;
        io::copy(&mut reader, &mut writer).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        writer.flush().map_err(|e| OpenFaceError::Io(e.to_string()))?;
        drop(writer);
        set_file_mode(&tmp, final_mode)?;
        fs::rename(&tmp, dst).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        Ok(())
    })();
    if let Err(err) = copy_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(CowTransferMode::AtomicCopy)
}

/// Resolves the standard Hugging Face Hub cache root (`HF_HUB_CACHE` -> `$HF_HOME/hub` ->
/// `~/.cache/huggingface/hub`).
pub fn default_hf_hub_cache_dir() -> Option<PathBuf> {
    if let Ok(v) = std::env::var("HF_HUB_CACHE") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Ok(v) = std::env::var("HF_HOME") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("hub"));
        }
    }
    home_dir().map(|h| h.join(".cache").join("huggingface").join("hub"))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Canonical Hugging Face hub cache folder (`models--<org>--<repo>` or `datasets--<org>--<repo>`),
/// strictly rejecting traversal or unsafe path characters.
pub fn hf_repo_cache_folder(repo_type: &str, repo_id: &str) -> Result<String, OpenFaceError> {
    let clean = repo_id.trim().trim_matches('/');
    let parts: Vec<&str> = clean.split('/').collect();
    if parts.len() != 2 {
        return Err(OpenFaceError::InvalidPayload(format!(
            "hf-cache: repo_id must be org/name (got '{repo_id}')"
        )));
    }
    for seg in &parts {
        if seg.is_empty()
            || *seg == "."
            || *seg == ".."
            || seg.chars().any(|c| matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'))
        {
            return Err(OpenFaceError::InvalidPayload(format!(
                "hf-cache: unsafe repo_id segment '{seg}'"
            )));
        }
    }
    let prefix = match repo_type.trim().to_ascii_lowercase().as_str() {
        "" | "model" => "models--",
        "dataset" => "datasets--",
        other => {
            return Err(OpenFaceError::InvalidPayload(format!(
                "hf-cache: unsupported repo_type '{other}'"
            )));
        }
    };
    Ok(format!("{prefix}{}--{}", parts[0], parts[1]))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfCacheExportResult {
    pub hub_dir: String,
    pub repo_cache_dir: String,
    pub blobs_dir: String,
    pub snapshot_path: String,
    pub repo_id: String,
    pub revision: String,
    pub files_written: usize,
    pub total_bytes: u64,
    pub cow_clones: usize,
    pub atomic_copies: usize,
    pub ref_updated: bool,
}

fn relative_blob_link(rel_path: &str, sha256: &str) -> PathBuf {
    // snapshots/<rev>/<rel_path> -> ../../blobs/<sha256> (+ one "../" per subdir in rel_path)
    let subdir_depth = rel_path.matches('/').count();
    let mut target = PathBuf::new();
    for _ in 0..(2 + subdir_depth) {
        target.push("..");
    }
    target.push("blobs");
    target.push(sha256);
    target
}

fn create_snapshot_link(dst_link: &Path, rel_blob: &Path, abs_blob: &Path) -> Result<(), OpenFaceError> {
    if let Some(parent) = dst_link.parent() {
        fs::create_dir_all(parent).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    }
    if fs::symlink_metadata(dst_link).is_ok() {
        fs::remove_file(dst_link).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    }
    #[cfg(unix)]
    {
        let _ = abs_blob;
        std::os::unix::fs::symlink(rel_blob, dst_link)
            .map_err(|e| OpenFaceError::Io(format!("hf-cache symlink failed: {e}")))
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_file(rel_blob, dst_link).is_err() {
            // Safe intra-HF-cache hardlink fallback when Windows Developer Mode is off:
            // `abs_blob` was already isolated-copied out of Cloak's `payloads/`.
            fs::hard_link(abs_blob, dst_link)
                .map_err(|e| OpenFaceError::Io(format!("hf-cache link fallback failed: {e}")))?;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = rel_blob;
        cow_clone_or_atomic_copy(abs_blob, dst_link, 0o644).map(|_| ())
    }
}

fn load_committed_install(
    data_dir: &Path,
    install_id: &str,
) -> Result<(crate::coordinator::CommittedInstallRecord, crate::coordinator::SharePermissionRecord), OpenFaceError> {
    let journal = ModelDistributionCoordinator::read_journal(data_dir)
        .map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let inst = journal
        .installs
        .get(install_id)
        .cloned()
        .ok_or_else(|| OpenFaceError::InvalidPayload(format!("Committed install '{install_id}' not found.")))?;
    let share_root = data_dir.join("model-share");
    let perm = ModelDistributionCoordinator::read_share_permission(&share_root, &inst)
        .map_err(|e| OpenFaceError::VerificationFailed(format!("missing verified artifact record: {e}")))?;
    Ok((inst, perm))
}

fn verify_pinned_payload(
    payload_dir: &Path,
    pin: &crate::contracts::ArtifactFilePin,
    context: &str,
) -> Result<(PathBuf, String, u64), OpenFaceError> {
    validate_safe_relative_path(&pin.path)
        .map_err(|e| OpenFaceError::VerificationFailed(e.to_string()))?;
    let sha = pin.sha256.trim().to_ascii_lowercase();
    if !is_hex_lower(&sha, 64) {
        return Err(OpenFaceError::VerificationFailed(format!(
            "invalid SHA-256 pin for '{}'",
            pin.path
        )));
    }
    let expected_size: u64 = pin.size_decimal.parse().map_err(|_| {
        OpenFaceError::VerificationFailed(format!("invalid pinned size for '{}'", pin.path))
    })?;
    let src_path = payload_dir.join(&pin.path);
    let (actual_sha, actual_size) = sha256_regular_file(&src_path)?;
    if actual_size != expected_size || actual_sha != sha {
        return Err(OpenFaceError::VerificationFailed(format!(
            "payload integrity check failed for '{}' before {context}",
            pin.path
        )));
    }
    Ok((src_path, sha, expected_size))
}

/// Exports a committed, SHA-256-verified Cloak Swarm install into the native Hugging Face Hub
/// cache layout (`blobs/<sha256>` + relative `snapshots/<rev>/<path>` symlinks + atomic
/// `refs/main`) using D10-safe CoW clones (APFS `clonefile` / Linux `FICLONE`) or atomic copies.
pub fn export_install_to_hf_cache(
    data_dir: &Path,
    install_id: &str,
    hub_dir_override: Option<&Path>,
    preserve_existing_ref: bool,
) -> Result<HfCacheExportResult, OpenFaceError> {
    let (inst, perm) = load_committed_install(data_dir, install_id)?;

    let src_pin = perm.artifact.immutable_sources.first().ok_or_else(|| {
        OpenFaceError::VerificationFailed("artifact record lacks immutable Hugging Face source pin".into())
    })?;
    let repo_id = inst.repo_id.as_deref().unwrap_or(&src_pin.repo_id);
    let rev = src_pin.revision_sha.trim().to_ascii_lowercase();
    if !is_hex_lower(&rev, 40) {
        return Err(OpenFaceError::VerificationFailed(format!(
            "hf-cache export requires a 40-hex commit SHA (got '{}')",
            src_pin.revision_sha
        )));
    }
    let repo_type = if src_pin.kind.eq_ignore_ascii_case("dataset")
        || src_pin.kind.eq_ignore_ascii_case("huggingface-dataset")
    {
        "dataset"
    } else {
        "model"
    };
    let folder = hf_repo_cache_folder(repo_type, repo_id)?;
    let hub_dir = match hub_dir_override {
        Some(p) => p.to_path_buf(),
        None => default_hf_hub_cache_dir().ok_or_else(|| {
            OpenFaceError::Io("Could not resolve default Hugging Face cache directory.".into())
        })?,
    };
    if perm.artifact.files.is_empty() {
        return Err(OpenFaceError::VerificationFailed("install has zero pinned files".into()));
    }

    let repo_cache_dir = hub_dir.join(&folder);
    let blobs_dir = repo_cache_dir.join("blobs");
    let snapshot_dir = repo_cache_dir.join("snapshots").join(&rev);
    let refs_dir = repo_cache_dir.join("refs");
    for d in [&blobs_dir, &snapshot_dir, &refs_dir] {
        fs::create_dir_all(d).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    }

    let mut files_written = 0usize;
    let mut total_bytes = 0u64;
    let mut cow_clones = 0usize;
    let mut atomic_copies = 0usize;

    for pin in &perm.artifact.files {
        let (src_path, sha, expected_size) =
            verify_pinned_payload(&inst.payload_dir, pin, "HF cache export")?;

        let blob_path = blobs_dir.join(&sha);
        let already_valid_blob = match fs::symlink_metadata(&blob_path) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(OpenFaceError::VerificationFailed(format!(
                    "refusing to overwrite symlinked blob '{}'",
                    blob_path.display()
                )));
            }
            Ok(m) if m.is_file() && m.len() == expected_size => {
                sha256_regular_file(&blob_path)
                    .ok()
                    .is_some_and(|(existing_sha, existing_sz)| {
                        existing_sz == expected_size && existing_sha == sha
                    })
            }
            _ => false,
        };
        if !already_valid_blob {
            match cow_clone_or_atomic_copy(&src_path, &blob_path, 0o644)? {
                CowTransferMode::ApfsClonefile | CowTransferMode::LinuxFiclone => cow_clones += 1,
                CowTransferMode::AtomicCopy => atomic_copies += 1,
            }
        }
        let dst_link = snapshot_dir.join(&pin.path);
        let rel_blob = relative_blob_link(&pin.path, &sha);
        create_snapshot_link(&dst_link, &rel_blob, &blob_path)?;
        files_written += 1;
        total_bytes = total_bytes.saturating_add(expected_size);
    }

    let ref_main = refs_dir.join("main");
    if let Ok(m) = fs::symlink_metadata(&ref_main)
        && m.file_type().is_symlink()
    {
        return Err(OpenFaceError::VerificationFailed(format!(
            "refusing to overwrite symlinked refs/main at '{}'",
            ref_main.display()
        )));
    }
    let skip_ref = preserve_existing_ref
        && fs::read_to_string(&ref_main)
            .ok()
            .is_some_and(|s| is_hex_lower(&s.trim().to_ascii_lowercase(), 40));
    let mut ref_updated = false;
    if !skip_ref {
        let tmp_ref = refs_dir.join(format!(".cloak-ref-{}", Uuid::new_v4().simple()));
        fs::write(&tmp_ref, rev.as_bytes()).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        set_file_mode(&tmp_ref, 0o644)?;
        fs::rename(&tmp_ref, &ref_main).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        ref_updated = true;
    }

    Ok(HfCacheExportResult {
        hub_dir: hub_dir.to_string_lossy().into_owned(),
        repo_cache_dir: repo_cache_dir.to_string_lossy().into_owned(),
        blobs_dir: blobs_dir.to_string_lossy().into_owned(),
        snapshot_path: snapshot_dir.to_string_lossy().into_owned(),
        repo_id: repo_id.to_string(),
        revision: rev,
        files_written,
        total_bytes,
        cow_clones,
        atomic_copies,
        ref_updated,
    })
}

/// Returns true for shared tokenizers, configs, and docs commonly byte-identical across many
/// models in the same architecture family (`openface-ai/openface` `pkg/crossseed/crossseed.go`).
pub fn is_shared_tokenizer_or_metadata(rel_path: &str, size_bytes: u64) -> bool {
    let norm = rel_path.trim().replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or(&norm).to_ascii_lowercase();
    if matches!(
        base.as_str(),
        "tokenizer.json"
            | "vocab.json"
            | "merges.txt"
            | "tokenizer.model"
            | "spiece.model"
            | "sentencepiece.bpe.model"
            | "tiktoken.model"
            | "vocab.txt"
            | "added_tokens.json"
            | "special_tokens_map.json"
            | "tokenizer_config.json"
            | "config.json"
            | "generation_config.json"
            | "preprocessor_config.json"
            | "chat_template.jinja"
            | "readme.md"
            | "license"
            | "license.txt"
            | "license.md"
            | ".gitattributes"
    ) {
        return true;
    }
    if size_bytes < 50 * 1024 * 1024
        && let Some(ext) = Path::new(&base).extension().and_then(|e| e.to_str())
        && matches!(
            ext,
            "json" | "txt" | "md" | "yaml" | "yml" | "cfg" | "ini" | "toml" | "jinja" | "py" | "tiktoken" | "bpe"
        )
    {
        return true;
    }
    false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModelRoot {
    pub label: String,
    pub path: String,
}

/// Discovers existing, deduplicated AI weight cache roots (Hugging Face, ModelScope, LM Studio,
/// Ollama blobs, llama.cpp, ComfyUI). Intentionally NEVER touches `~/Documents` or `~/Downloads`
/// on macOS/Linux.
pub fn discover_default_model_dirs_for_home(home: Option<&Path>, include_env_overrides: bool) -> Vec<DiscoveredModelRoot> {
    let mut candidates: Vec<(&str, PathBuf)> = Vec::new();

    if include_env_overrides {
        if let Some(hf) = default_hf_hub_cache_dir() {
            candidates.push(("Hugging Face Hub", hf));
        }
    } else if let Some(h) = home {
        candidates.push(("Hugging Face Hub", h.join(".cache/huggingface/hub")));
    }
    if include_env_overrides
        && let Ok(ms) = std::env::var("MODELSCOPE_CACHE")
        && !ms.trim().is_empty()
    {
        candidates.push(("ModelScope Hub", PathBuf::from(ms.trim())));
    } else if let Some(h) = home {
        candidates.push(("ModelScope Hub", h.join(".cache/modelscope/hub")));
    }
    if let Some(h) = home {
        candidates.push(("LM Studio", h.join(".cache/lm-studio/models")));
        candidates.push(("LM Studio", h.join(".lmstudio/models")));
    }
    if include_env_overrides
        && let Ok(ol) = std::env::var("OLLAMA_MODELS")
        && !ol.trim().is_empty()
    {
        candidates.push(("Ollama Blobs", PathBuf::from(ol.trim()).join("blobs")));
    } else if let Some(h) = home {
        candidates.push(("Ollama Blobs", h.join(".ollama/models/blobs")));
    }
    if let Some(h) = home {
        candidates.push(("llama.cpp Cache", h.join("Library/Caches/llama.cpp")));
        candidates.push(("llama.cpp Cache", h.join(".cache/llama.cpp")));
        candidates.push(("ComfyUI Models", h.join("ComfyUI/models")));
        candidates.push(("ComfyUI Models", h.join("comfyui/models")));
    }

    #[cfg(windows)]
    if include_env_overrides {
        if let Ok(lad) = std::env::var("LOCALAPPDATA")
            && !lad.trim().is_empty()
        {
            let base = PathBuf::from(lad.trim());
            candidates.push(("Hugging Face Hub", base.join("HuggingFace/hub")));
            candidates.push(("llama.cpp Cache", base.join("llama.cpp")));
            candidates.push(("Ollama Blobs", base.join("Ollama/models/blobs")));
            candidates.push(("LM Studio", base.join("LM Studio/models")));
            candidates.push(("ComfyUI Models", base.join("ComfyUI/models")));
        }
    }

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (label, path) in candidates {
        let Ok(meta) = fs::metadata(&path) else { continue };
        if !meta.is_dir() {
            continue;
        }
        let canonical = fs::canonicalize(&path).unwrap_or(path.clone());
        if seen.insert(canonical) {
            out.push(DiscoveredModelRoot {
                label: label.into(),
                path: path.to_string_lossy().into_owned(),
            });
        }
    }
    out
}

pub fn discover_default_model_dirs() -> Vec<DiscoveredModelRoot> {
    discover_default_model_dirs_for_home(home_dir().as_deref(), true)
}

/// Returns `true` when `canon` falls inside Cloak's entire `data_dir` (credentials, wallet,
/// science, model-share) or sensitive host credential/system directories (`~/.ssh`, `~/.gnupg`,
/// `~/.aws`, `~/.kube`, Keychains, `/etc`, etc.).
pub fn is_protected_dedupe_path(canon: &Path, protected_data_dir: Option<&Path>) -> bool {
    if protected_data_dir.is_some_and(|p| canon.starts_with(p)) {
        return true;
    }
    let parts: Vec<String> = canon
        .components()
        .filter_map(|c| match c {
            Component::Normal(os) => Some(os.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    if parts.iter().any(|p| {
        matches!(
            p.as_str(),
            ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker" | ".password-store" | ".gcloud" | ".azure" | "keychains"
        )
    }) {
        return true;
    }
    for win in parts.windows(2) {
        if matches!(
            (win[0].as_str(), win[1].as_str()),
            (".config", "gcloud" | "gh")
                | ("library", "keychains")
                | ("application support", "regentscloak" | "cloak")
                | ("microsoft", "protect" | "credentials")
        ) {
            return true;
        }
    }
    #[cfg(unix)]
    {
        for sys in ["/etc", "/private/etc", "/var/db", "/private/var/db", "/System", "/proc", "/sys", "/dev", "/root"] {
            if canon.starts_with(Path::new(sys)) {
                return true;
            }
        }
    }
    false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossSeedMatchedFile {
    pub manifest_path: String,
    pub local_path: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossSeedRepoMatch {
    pub repo_id: String,
    pub repo_type: String,
    pub revision: String,
    pub infohash_v1: String,
    pub infohash_v2: String,
    pub license: Option<String>,
    pub is_official_org: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typosquat_of: Option<String>,
    pub seeding_eligible: bool,
    pub seeding_denial_reason: Option<String>,
    pub full_match: bool,
    pub already_installed: bool,
    pub matched_files: Vec<CrossSeedMatchedFile>,
    pub matched_bytes: u64,
    pub total_files: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossSeedScanStats {
    pub files_visited: usize,
    pub size_candidates: usize,
    pub files_hashed: usize,
    pub cache_hits: usize,
    pub bytes_hashed: u64,
    pub matched_repos: usize,
    pub full_repos: usize,
    pub matched_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossSeedScanResult {
    pub matches: Vec<CrossSeedRepoMatch>,
    pub stats: CrossSeedScanStats,
    pub scanned_dirs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedFileHash {
    size: u64,
    mod_nanos: u128,
    sha256: String,
}

const MAX_HASH_CACHE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CROSS_SEED_DEPTH: usize = 24;
const MAX_CROSS_SEED_FILES: usize = 100_000;

fn hash_cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join("model-share/openface-cache/cross-seed-hash-cache.json")
}

fn load_hash_cache(path: &Path) -> HashMap<String, CachedFileHash> {
    let Ok(f) = File::open(path) else { return HashMap::new(); };
    if f.metadata().is_ok_and(|m| m.len() > MAX_HASH_CACHE_BYTES) {
        return HashMap::new();
    }
    let mut buf = Vec::new();
    if f.take(MAX_HASH_CACHE_BYTES + 1).read_to_end(&mut buf).is_err() || buf.len() as u64 > MAX_HASH_CACHE_BYTES {
        return HashMap::new();
    }
    serde_json::from_slice(&buf).unwrap_or_default()
}

fn infer_local_repo_root(local_path: &Path, manifest_rel: &str) -> Option<PathBuf> {
    let dir = local_path.parent()?.to_path_buf();
    let rel_norm = manifest_rel.trim().trim_start_matches('/');
    let rel_dir = Path::new(rel_norm).parent();
    let Some(rel_dir) = rel_dir.filter(|p| !p.as_os_str().is_empty()) else {
        return Some(dir);
    };
    let parts: Vec<&str> = rel_dir.iter().filter_map(|s| s.to_str()).collect();
    let mut cur = dir.clone();
    for part in parts.iter().rev() {
        if cur.file_name().and_then(|s| s.to_str()) != Some(*part) {
            return Some(dir);
        }
        cur = cur.parent()?.to_path_buf();
    }
    Some(cur)
}

fn walk_regular_files(root: &Path, out: &mut Vec<PathBuf>) {
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= MAX_CROSS_SEED_FILES || visited >= MAX_CROSS_SEED_FILES * 2 {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            if out.len() >= MAX_CROSS_SEED_FILES || visited > MAX_CROSS_SEED_FILES * 2 {
                return;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                if depth >= MAX_CROSS_SEED_DEPTH
                    || matches!(name_str.as_ref(), ".openface" | "seed-links" | ".git" | ".pad" | "model-share")
                {
                    continue;
                }
                stack.push((path, depth + 1));
            } else if ft.is_file() {
                out.push(path);
            }
        }
    }
}

fn lookup_or_hash_cached(
    cache: &mut HashMap<String, CachedFileHash>,
    path: &Path,
    size: u64,
    fm: &fs::Metadata,
) -> Option<(String, bool, u64)> {
    let mod_nanos = fm
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key = path.to_string_lossy().into_owned();
    if let Some(cached) = cache.get(&key)
        && cached.size == size
        && cached.mod_nanos == mod_nanos
        && is_hex_lower(&cached.sha256, 64)
    {
        return Some((cached.sha256.clone(), true, 0));
    }
    let (digest, hashed_bytes) = sha256_regular_file(path).ok()?;
    cache.insert(key, CachedFileHash { size, mod_nanos, sha256: digest.clone() });
    Some((digest, false, hashed_bytes))
}

fn persist_hash_cache(cache_file: &Path, cache: &HashMap<String, CachedFileHash>) {
    if let Some(parent) = cache_file.parent()
        && make_owner_only_dir(parent).is_ok()
        && let Ok(bytes) = serde_json::to_vec(cache)
    {
        let _ = write_owner_only_atomically(cache_file, &bytes);
    }
}

/// Scans opt-in local model directories by exact byte-size pre-filter -> SHA-256 against Cloak's
/// locally verified OpenFace snapshot, enforcing the 1 MiB + shared-tokenizer anchor guard.
pub fn scan_local_dirs_for_cross_seed(
    data_dir: &Path,
    dirs: &[PathBuf],
    min_anchor_bytes: Option<u64>,
) -> Result<CrossSeedScanResult, OpenFaceError> {
    if dirs.is_empty() {
        return Err(OpenFaceError::InvalidPayload(
            "Provide at least one local directory to scan for cross-seeding.".into(),
        ));
    }
    let (entries, mirror_url, via_tor) = load_verified_snapshot_entries(data_dir)?;
    let min_anchor = min_anchor_bytes.filter(|&b| b > 0).unwrap_or(DEFAULT_MIN_ANCHOR_BYTES);

    let mut sizes_needed: BTreeSet<u64> = BTreeSet::new();
    let mut by_sha: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for (ei, entry) in entries.iter().enumerate() {
        for (fi, f) in entry.manifest.files.iter().enumerate() {
            if f.size_bytes > 0 {
                sizes_needed.insert(f.size_bytes);
                by_sha.entry(f.sha256.to_ascii_lowercase()).or_default().push((ei, fi));
            }
        }
    }

    let cache_file = hash_cache_path(data_dir);
    let mut hash_cache = load_hash_cache(&cache_file);
    let mut cache_dirty = false;
    let mut stats = CrossSeedScanStats::default();
    let mut scanned_dirs = Vec::new();
    let mut seen_roots = BTreeSet::new();
    let mut matched_local: Vec<(PathBuf, u64, String)> = Vec::new();

    for raw_dir in dirs {
        let Ok(meta) = fs::metadata(raw_dir) else { continue };
        if !meta.is_dir() {
            continue;
        }
        let canon = fs::canonicalize(raw_dir).unwrap_or_else(|_| raw_dir.clone());
        if !seen_roots.insert(canon.clone()) {
            continue;
        }
        scanned_dirs.push(canon.to_string_lossy().into_owned());

        let mut files = Vec::new();
        walk_regular_files(&canon, &mut files);
        for file_path in files {
            let Ok(fm) = fs::symlink_metadata(&file_path) else { continue };
            if fm.file_type().is_symlink() || !fm.is_file() || fm.len() == 0 {
                continue;
            }
            stats.files_visited += 1;
            let size = fm.len();
            if !sizes_needed.contains(&size) {
                continue;
            }
            stats.size_candidates += 1;
            let Some((sha, hit, hashed_bytes)) =
                lookup_or_hash_cached(&mut hash_cache, &file_path, size, &fm)
            else {
                continue;
            };
            if hit {
                stats.cache_hits += 1;
            } else {
                stats.files_hashed += 1;
                stats.bytes_hashed = stats.bytes_hashed.saturating_add(hashed_bytes);
                cache_dirty = true;
            }
            if by_sha.contains_key(&sha) {
                matched_local.push((file_path, size, sha));
            }
        }
    }

    if cache_dirty {
        persist_hash_cache(&cache_file, &hash_cache);
    }

    struct RepoAcc {
        anchor_dirs: BTreeSet<PathBuf>,
        by_rel: BTreeMap<String, CrossSeedMatchedFile>,
    }
    let mut by_repo: BTreeMap<usize, RepoAcc> = BTreeMap::new();

    // Pass 1: Anchor repos with real weight/data files (>= min_anchor and not shared tokenizer/metadata)
    // or uniquely matched small repos (< min_anchor).
    for (local_path, size, sha) in &matched_local {
        let Some(refs) = by_sha.get(sha) else { continue };
        for &(ei, fi) in refs {
            let entry = &entries[ei];
            let mf = &entry.manifest.files[fi];
            if mf.size_bytes != *size {
                continue;
            }
            let is_anchor = (*size >= min_anchor && !is_shared_tokenizer_or_metadata(&mf.path, *size))
                || (entry.manifest.total_size_bytes < min_anchor && refs.len() == 1);
            if !is_anchor {
                continue;
            }
            let acc = by_repo.entry(ei).or_insert_with(|| RepoAcc {
                anchor_dirs: BTreeSet::new(),
                by_rel: BTreeMap::new(),
            });
            acc.by_rel.entry(mf.path.clone()).or_insert_with(|| CrossSeedMatchedFile {
                manifest_path: mf.path.clone(),
                local_path: local_path.to_string_lossy().into_owned(),
                size_bytes: *size,
                sha256: sha.clone(),
            });
            if let Some(root_dir) = infer_local_repo_root(local_path, &mf.path) {
                acc.anchor_dirs.insert(root_dir);
            }
        }
    }

    // Pass 2: Attach co-located small files (config.json, tokenizer.json, LICENSE) only inside anchored dirs.
    for (local_path, size, sha) in &matched_local {
        let Some(refs) = by_sha.get(sha) else { continue };
        for &(ei, fi) in refs {
            let Some(acc) = by_repo.get_mut(&ei) else { continue };
            let mf = &entries[ei].manifest.files[fi];
            if mf.size_bytes != *size || acc.by_rel.contains_key(&mf.path) {
                continue;
            }
            let Some(local_root) = infer_local_repo_root(local_path, &mf.path) else { continue };
            if !acc.anchor_dirs.contains(&local_root) {
                continue;
            }
            acc.by_rel.insert(
                mf.path.clone(),
                CrossSeedMatchedFile {
                    manifest_path: mf.path.clone(),
                    local_path: local_path.to_string_lossy().into_owned(),
                    size_bytes: *size,
                    sha256: sha.clone(),
                },
            );
        }
    }

    let installed_repos: BTreeSet<String> = ModelDistributionCoordinator::read_journal(data_dir)
        .map(|j| {
            j.installs
                .values()
                .filter_map(|i| i.repo_id.as_deref().map(str::to_ascii_lowercase))
                .collect()
        })
        .unwrap_or_default();

    let mut matches = Vec::new();
    for (ei, acc) in by_repo {
        if acc.by_rel.is_empty() {
            continue;
        }
        let entry = &entries[ei];
        let audited = audit_openface_entry_for_transport(&mirror_url, entry, via_tor);
        let non_empty_count = entry.manifest.files.iter().filter(|f| f.size_bytes > 0).count();
        let matched_files: Vec<CrossSeedMatchedFile> = acc.by_rel.into_values().collect();
        let matched_bytes: u64 = matched_files.iter().map(|f| f.size_bytes).sum();
        let full_match = non_empty_count > 0 && matched_files.len() >= non_empty_count;
        if full_match {
            stats.full_repos += 1;
        }
        stats.matched_bytes = stats.matched_bytes.saturating_add(matched_bytes);
        let already_installed = installed_repos.contains(&audited.repo_id.to_ascii_lowercase());
        matches.push(CrossSeedRepoMatch {
            repo_id: audited.repo_id.clone(),
            repo_type: audited.repo_type,
            revision: audited.revision,
            infohash_v1: audited.infohash_v1,
            infohash_v2: audited.infohash_v2,
            license: audited.license,
            is_official_org: is_official_org(&audited.repo_id),
            typosquat_of: typosquat_target(&audited.repo_id),
            seeding_eligible: audited.seeding_eligible,
            seeding_denial_reason: audited.seeding_denial_reason,
            full_match,
            already_installed,
            matched_files,
            matched_bytes,
            total_files: entry.manifest.files.len(),
            total_bytes: entry.manifest.total_size_bytes,
        });
    }

    matches.sort_by(|a, b| {
        b.full_match
            .cmp(&a.full_match)
            .then_with(|| b.seeding_eligible.cmp(&a.seeding_eligible))
            .then_with(|| b.matched_bytes.cmp(&a.matched_bytes))
            .then_with(|| a.repo_id.cmp(&b.repo_id))
    });
    stats.matched_repos = matches.len();
    Ok(CrossSeedScanResult { matches, stats, scanned_dirs })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossSeedIngestResult {
    pub install_id: String,
    pub repo_id: String,
    pub revision: String,
    pub infohash_v1: String,
    pub files_ingested: usize,
    pub total_bytes: u64,
    pub cow_clones: usize,
    pub atomic_copies: usize,
    pub seeding_eligible: bool,
}

/// Prepares a D10-safe CoW-isolated `OpenFaceVerifiedPackage` + staged file directory for an
/// opt-in cross-seed match: clones external files with independent inodes (`clonefile`/`FICLONE`),
/// re-verifies every file's SHA-256 and exact BEP-52 hybrid `infohash_v1`/`infohash_v2` against
/// the locally verified OpenFace snapshot, and enforces strict permissive SPDX before commit.
pub(crate) fn stage_cross_seed_package(
    data_dir: &Path,
    staging_dir: &Path,
    infohash_v2: &str,
    matched_files: &[CrossSeedMatchedFile],
) -> Result<(OpenFaceVerifiedPackage, usize, usize), OpenFaceError> {
    let target_v2 = infohash_v2.trim().to_ascii_lowercase();
    if !is_hex_lower(&target_v2, 64) {
        return Err(OpenFaceError::InvalidPayload("Cross-seed ingest requires a valid 64-hex infohash_v2.".into()));
    }
    let (entries, mirror_url, via_tor) = load_verified_snapshot_entries(data_dir)?;
    let entry: OpenFaceCatalogEntry = entries
        .into_iter()
        .find(|e| e.manifest.infohash_v2.eq_ignore_ascii_case(&target_v2))
        .ok_or_else(|| {
            OpenFaceError::VerificationFailed(
                "Cross-seed repository is not present in the locally verified OpenFace snapshot.".into(),
            )
        })?;

    let raw_lic = entry.manifest.license.trim();
    if raw_lic.is_empty() || !is_permissive_spdx_for_seeding(raw_lic) {
        return Err(OpenFaceError::PolicyDenied(format!(
            "Cross-seed ingest refused: license '{}' is not in Cloak's permissive SPDX allowlist.",
            if raw_lic.is_empty() { "missing" } else { raw_lic }
        )));
    }

    let matched_map: HashMap<&str, &CrossSeedMatchedFile> = matched_files
        .iter()
        .map(|f| (f.manifest_path.as_str(), f))
        .collect();
    make_owner_only_dir(staging_dir).map_err(|e| OpenFaceError::Io(e.to_string()))?;

    let mut cow_clones = 0usize;
    let mut atomic_copies = 0usize;
    let mut pack_inputs: Vec<(String, PathBuf, u64)> = Vec::with_capacity(entry.manifest.files.len());

    for mf in &entry.manifest.files {
        validate_safe_relative_path(&mf.path)
            .map_err(|e| OpenFaceError::VerificationFailed(e.to_string()))?;
        let dst = staging_dir.join(&mf.path);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        }
        if mf.size_bytes == 0 {
            fs::write(&dst, b"").map_err(|e| OpenFaceError::Io(e.to_string()))?;
            set_file_mode(&dst, 0o600)?;
        } else {
            let matched = matched_map.get(mf.path.as_str()).ok_or_else(|| {
                OpenFaceError::VerificationFailed(format!(
                    "Cross-seed ingest requires a complete match; missing '{}'.",
                    mf.path
                ))
            })?;
            let src = Path::new(&matched.local_path);
            match cow_clone_or_atomic_copy(src, &dst, 0o600)? {
                CowTransferMode::ApfsClonefile | CowTransferMode::LinuxFiclone => cow_clones += 1,
                CowTransferMode::AtomicCopy => atomic_copies += 1,
            }
            let (actual_sha, actual_size) = sha256_regular_file(&dst)?;
            if actual_size != mf.size_bytes || !actual_sha.eq_ignore_ascii_case(&mf.sha256) {
                return Err(OpenFaceError::VerificationFailed(format!(
                    "SHA-256 verification failed on cloned file '{}'",
                    mf.path
                )));
            }
        }
        pack_inputs.push((mf.path.clone(), dst, mf.size_bytes));
    }

    let packing_profile = PackingProfile::from_manifest_version(&entry.manifest.packing_version)?;
    let torrent_name = canonical_subset_name(
        &entry.manifest.repo_id,
        &entry.manifest.subset,
        &entry.manifest.revision,
    );
    let packed = pack_openface_hybrid_files_with_profile(
        &torrent_name,
        &pack_inputs,
        packing_profile,
        Some(entry.manifest.piece_length),
        &[],
        &[],
    )?;
    if !packed.infohash_v1.eq_ignore_ascii_case(&entry.manifest.infohash_v1)
        || !packed.infohash_v2.eq_ignore_ascii_case(&entry.manifest.infohash_v2)
    {
        return Err(OpenFaceError::VerificationFailed(format!(
            "Packed hybrid infohash ({}/{}) did not match verified OpenFace snapshot ({}/{})",
            packed.infohash_v1, packed.infohash_v2, entry.manifest.infohash_v1, entry.manifest.infohash_v2
        )));
    }
    let pkg = build_verified_package_with_includes(&mirror_url, entry, packed.torrent_bytes, &[], via_tor)?;
    Ok((pkg, cow_clones, atomic_copies))
}

// ---------------------------------------------------------------------------
// Sprint 2: 4 KiB Head+Tail Local Weight Deduplication (D10-Safe OS CoW Only)
// ---------------------------------------------------------------------------

pub const DEDUPE_MIN_BYTES: u64 = 64 * 1024;
const PREHASH_EDGE_BYTES: usize = 4096;

/// Fast 4 KiB head + 4 KiB tail + little-endian byte-size pre-hash (`openface/cmd/openface/dedupe.go`).
/// Eliminates almost all false size-collisions before paying for full-file SHA-256.
pub fn quick_prehash_file(path: &Path) -> Result<([u8; 32], u64), OpenFaceError> {
    let mut f = open_regular_nofollow(path)?;
    let size = f.metadata().map_err(|e| OpenFaceError::Io(e.to_string()))?.len();
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());
    if size <= (PREHASH_EDGE_BYTES * 2) as u64 {
        let mut buf = Vec::with_capacity(size as usize);
        f.read_to_end(&mut buf).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        hasher.update(&buf);
    } else {
        let mut head = [0u8; PREHASH_EDGE_BYTES];
        f.read_exact(&mut head).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        hasher.update(head);
        f.seek(SeekFrom::End(-(PREHASH_EDGE_BYTES as i64)))
            .map_err(|e| OpenFaceError::Io(e.to_string()))?;
        let mut tail = [0u8; PREHASH_EDGE_BYTES];
        f.read_exact(&mut tail).map_err(|e| OpenFaceError::Io(e.to_string()))?;
        hasher.update(tail);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    Ok((out, size))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DedupeGroupSummary {
    pub sha256: String,
    pub file_size_bytes: u64,
    pub reclaimable_bytes: u64,
    pub canonical_path: String,
    pub duplicate_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeightDedupeReport {
    pub dry_run: bool,
    pub scanned_dirs: Vec<String>,
    pub files_scanned: usize,
    pub prehash_candidates: usize,
    pub files_hashed: usize,
    pub duplicate_groups: Vec<DedupeGroupSummary>,
    pub duplicate_files: usize,
    pub reclaimable_bytes: u64,
    pub files_deduped: usize,
    pub reclaimed_bytes: u64,
    pub cow_unsupported_skipped: usize,
    pub note: String,
}

fn cow_replace_only_independent_inode(
    src: &Path,
    dst: &Path,
    expected_sha256: &str,
    expected_size: u64,
) -> Result<bool, OpenFaceError> {
    // TOCTOU guard: re-verify `dst` is still a regular non-symlink file with the exact same
    // byte length and SHA-256 right before replacing it with a CoW clone of `src`.
    let dst_meta = fs::symlink_metadata(dst).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    if dst_meta.file_type().is_symlink() || !dst_meta.is_file() || dst_meta.len() != expected_size {
        return Ok(false);
    }
    let (dst_sha, dst_sz) = sha256_regular_file(dst)?;
    if dst_sz != expected_size || !dst_sha.eq_ignore_ascii_case(expected_sha256) {
        return Ok(false);
    }
    let parent = dst.parent().ok_or_else(|| OpenFaceError::Io("dedupe target lacks parent".into()))?;
    let tmp = parent.join(format!(".cloak-dedupe-{}", Uuid::new_v4().simple()));
    #[cfg(unix)]
    let orig_mode = {
        use std::os::unix::fs::PermissionsExt as _;
        dst_meta.permissions().mode() & 0o777
    };
    #[cfg(not(unix))]
    let orig_mode = 0o600u32;

    if try_os_cow_clone(src, &tmp)?.is_some() {
        if let Ok((tmp_sha, tmp_sz)) = sha256_regular_file(&tmp)
            && tmp_sz == expected_size
            && tmp_sha.eq_ignore_ascii_case(expected_sha256)
        {
            let _ = set_file_mode(&tmp, orig_mode);
            if fs::rename(&tmp, dst).is_ok() {
                return Ok(true);
            }
        }
        let _ = fs::remove_file(&tmp);
    }
    Ok(false)
}

/// Scans opt-in AI model cache directories for byte-identical duplicate weights (`>= 64 KiB`)
/// using 4 KiB head+tail pre-hashing -> SHA-256. When `apply_cow == true`, reclaims disk blocks
/// strictly via OS CoW clones (`clonefile` on APFS / `FICLONE` on Linux Btrfs/XFS — independent
/// inodes, never hard-linking across writable caches and never mutating Cloak's `payloads/`).
pub fn scan_and_dedupe_local_weights(
    data_dir: &Path,
    dirs: &[PathBuf],
    apply_cow: bool,
) -> Result<WeightDedupeReport, OpenFaceError> {
    let target_dirs: Vec<PathBuf> = if dirs.is_empty() {
        discover_default_model_dirs()
            .into_iter()
            .map(|r| PathBuf::from(r.path))
            .collect()
    } else {
        dirs.to_vec()
    };

    let mut scanned_dirs = Vec::new();
    let mut seen_roots = BTreeSet::new();
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut files_scanned = 0usize;
    let protected_data_root = fs::canonicalize(data_dir).ok();

    for raw in &target_dirs {
        let Ok(meta) = fs::metadata(raw) else { continue };
        if !meta.is_dir() {
            continue;
        }
        let Ok(canon) = fs::canonicalize(raw) else { continue };
        if is_protected_dedupe_path(&canon, protected_data_root.as_deref()) {
            continue;
        }
        if !seen_roots.insert(canon.clone()) {
            continue;
        }
        scanned_dirs.push(canon.to_string_lossy().into_owned());
        let mut files = Vec::new();
        walk_regular_files(&canon, &mut files);
        for fpath in files {
            if is_protected_dedupe_path(&fpath, protected_data_root.as_deref()) {
                continue;
            }
            let Ok(fm) = fs::symlink_metadata(&fpath) else { continue };
            if fm.file_type().is_symlink() || !fm.is_file() {
                continue;
            }
            files_scanned += 1;
            let sz = fm.len();
            if sz >= DEDUPE_MIN_BYTES {
                by_size.entry(sz).or_default().push(fpath);
            }
        }
    }

    let mut by_prehash: HashMap<([u8; 32], u64), Vec<PathBuf>> = HashMap::new();
    let mut prehash_candidates = 0usize;
    for (_sz, group) in by_size {
        if group.len() < 2 {
            continue;
        }
        for path in group {
            prehash_candidates += 1;
            if let Ok(key) = quick_prehash_file(&path) {
                by_prehash.entry(key).or_default().push(path);
            }
        }
    }

    let cache_file = hash_cache_path(data_dir);
    let mut hash_cache = load_hash_cache(&cache_file);
    let mut cache_dirty = false;
    let mut files_hashed = 0usize;
    let mut by_sha: HashMap<(String, u64), Vec<PathBuf>> = HashMap::new();

    for ((_, sz), group) in by_prehash {
        if group.len() < 2 {
            continue;
        }
        for path in group {
            let Ok(fm) = fs::symlink_metadata(&path) else { continue };
            if fm.file_type().is_symlink() || !fm.is_file() || fm.len() != sz {
                continue;
            }
            let Some((sha, hit, _)) = lookup_or_hash_cached(&mut hash_cache, &path, sz, &fm) else {
                continue;
            };
            if !hit {
                files_hashed += 1;
                cache_dirty = true;
            }
            by_sha.entry((sha, sz)).or_default().push(path);
        }
    }

    if cache_dirty {
        persist_hash_cache(&cache_file, &hash_cache);
    }

    let mut duplicate_groups = Vec::new();
    let mut duplicate_files = 0usize;
    let mut reclaimable_bytes = 0u64;
    let mut files_deduped = 0usize;
    let mut reclaimed_bytes = 0u64;
    let mut cow_unsupported_skipped = 0usize;

    for ((sha, sz), mut paths) in by_sha {
        if paths.len() < 2 {
            continue;
        }
        paths.sort();
        let canonical = paths.remove(0);
        let group_reclaimable = sz.saturating_mul(paths.len() as u64);
        duplicate_files += paths.len();
        reclaimable_bytes = reclaimable_bytes.saturating_add(group_reclaimable);

        if apply_cow {
            for dup in &paths {
                if cow_replace_only_independent_inode(&canonical, dup, &sha, sz)? {
                    files_deduped += 1;
                    reclaimed_bytes = reclaimed_bytes.saturating_add(sz);
                } else {
                    cow_unsupported_skipped += 1;
                }
            }
        }
        duplicate_groups.push(DedupeGroupSummary {
            sha256: sha,
            file_size_bytes: sz,
            reclaimable_bytes: group_reclaimable,
            canonical_path: canonical.to_string_lossy().into_owned(),
            duplicate_paths: paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        });
    }

    duplicate_groups.sort_by_key(|a| std::cmp::Reverse(a.reclaimable_bytes));
    let note = if !apply_cow {
        concat!(
            "Dry-run complete. Apply deduplication uses OS Copy-on-Write clones ",
            "(APFS clonefile / Linux FICLONE) with independent inodes — never hard-links across writable caches."
        )
    } else if cow_unsupported_skipped > 0 {
        "Deduplicated where OS Copy-on-Write cloning was supported; skipped volumes without CoW support to keep each app's cache isolated."
    } else {
        "Deduplicated duplicate weight files via OS Copy-on-Write clones with independent inodes."
    };

    Ok(WeightDedupeReport {
        dry_run: !apply_cow,
        scanned_dirs,
        files_scanned,
        prehash_candidates,
        files_hashed,
        duplicate_groups,
        duplicate_files,
        reclaimable_bytes,
        files_deduped,
        reclaimed_bytes,
        cow_unsupported_skipped,
        note: note.into(),
    })
}

// ---------------------------------------------------------------------------
// Sprint 2: Ollama Modelfile + Direct Import (`openface/cmd/openface/ollama.go`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OllamaExportResult {
    pub install_id: String,
    pub model_name: String,
    pub gguf_path: String,
    pub modelfile_path: String,
    pub cow_mode: CowTransferMode,
    pub ollama_installed: bool,
    pub imported_into_ollama: bool,
    pub command_hint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_output: Option<String>,
}

/// Validates an Ollama model name (`^[a-zA-Z0-9][a-zA-Z0-9._:/-]{0,127}$`, rejecting `..`).
pub fn validate_ollama_model_name(name: &str) -> Result<String, OpenFaceError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.contains("..") {
        return Err(OpenFaceError::InvalidPayload(
            "Ollama model name must be 1–128 characters (letters, digits, ., _, :, /, -; no '..').".into(),
        ));
    }
    let bytes = trimmed.as_bytes();
    if !bytes[0].is_ascii_alphanumeric()
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-'))
    {
        return Err(OpenFaceError::InvalidPayload(format!(
            "Invalid Ollama model name '{trimmed}'."
        )));
    }
    Ok(trimmed.to_string())
}

/// Rejects Modelfile injection characters (`< 0x20`, `0x7f`, `"`, `#`, `\u{2028}`, `\u{2029}`)
/// matching `openface/cmd/openface/ollama.go`.
pub fn validate_ollama_modelfile_path(path: &Path) -> Result<String, OpenFaceError> {
    let s = path
        .to_str()
        .ok_or_else(|| OpenFaceError::InvalidPayload("GGUF path is not valid UTF-8 for Modelfile.".into()))?;
    if s.is_empty()
        || s.chars()
            .any(|c| (c as u32) < 0x20 || c == '\x7f' || matches!(c, '"' | '#' | '\u{2028}' | '\u{2029}'))
    {
        return Err(OpenFaceError::InvalidPayload(
            "GGUF path contains characters unsafe for an Ollama Modelfile.".into(),
        ));
    }
    Ok(s.to_string())
}

fn default_ollama_name_for_install(repo_id: Option<&str>, gguf_rel: &str) -> String {
    let stem = repo_id
        .map(|r| r.replace('/', "-"))
        .unwrap_or_else(|| {
            Path::new(gguf_rel)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("cloak-model")
                .to_string()
        });
    let clean: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c.to_ascii_lowercase() } else { '-' })
        .take(96)
        .collect();
    let trimmed = clean.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if trimmed.is_empty() { "cloak-model".into() } else { trimmed.into() }
}

/// Exports a committed, SHA-256-verified GGUF bundle into an isolated D10-safe CoW export folder
/// with a `0600` `O_CREATE|O_EXCL` `Modelfile`, and optionally invokes `ollama create` directly
/// (no shell) if requested and installed.
pub fn export_install_to_ollama(
    data_dir: &Path,
    install_id: &str,
    model_name_override: Option<&str>,
    invoke_cli: bool,
) -> Result<OllamaExportResult, OpenFaceError> {
    let (inst, perm) = load_committed_install(data_dir, install_id)?;

    let gguf_pins: Vec<_> = perm
        .artifact
        .files
        .iter()
        .filter(|f| is_runnable_gguf_weight_path(&f.path))
        .collect();
    if gguf_pins.is_empty() {
        return Err(OpenFaceError::InvalidPayload(
            "This verified bundle does not contain a runnable GGUF weight file for Ollama export.".into(),
        ));
    }
    if gguf_pins.len() > 1 {
        return Err(OpenFaceError::InvalidPayload(
            concat!(
                "Ollama Modelfile export supports single-file GGUF bundles ",
                "(multi-shard GGUFs must be merged or run directly in Cloak Chat)."
            )
            .into(),
        ));
    }
    let pin = gguf_pins[0];
    let (src_path, _, _) = verify_pinned_payload(&inst.payload_dir, pin, "Ollama export")?;

    let model_name = match model_name_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => validate_ollama_model_name(custom)?,
        None => validate_ollama_model_name(&default_ollama_name_for_install(
            inst.repo_id.as_deref(),
            &pin.path,
        ))?,
    };

    let export_dir = data_dir
        .join("model-share/ollama-exports")
        .join(format!("{}-{}", install_id, Uuid::new_v4().simple()));
    make_owner_only_dir(&export_dir).map_err(|e| OpenFaceError::Io(e.to_string()))?;
    let leaf = Path::new(&pin.path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("model.gguf");
    let dst_gguf = export_dir.join(leaf);
    let cow_mode = cow_clone_or_atomic_copy(&src_path, &dst_gguf, 0o600)?;
    let safe_gguf_str = validate_ollama_modelfile_path(&dst_gguf)?;

    let modelfile_path = export_dir.join("Modelfile");
    let mut mf = create_new_owner_only_file(&modelfile_path)
        .map_err(|e| OpenFaceError::Io(format!("failed to create Modelfile: {e}")))?;
    writeln!(mf, "FROM {safe_gguf_str}")
        .map_err(|e| OpenFaceError::Io(format!("failed to write Modelfile: {e}")))?;
    mf.flush().map_err(|e| OpenFaceError::Io(e.to_string()))?;
    drop(mf);

    let command_hint = format!("ollama create {model_name} -f \"{}\"", modelfile_path.display());
    let ollama_installed = Command::new("ollama")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());

    let mut imported_into_ollama = false;
    let mut cli_output = None;
    if invoke_cli && ollama_installed {
        let out = Command::new("ollama")
            .arg("create")
            .arg(&model_name)
            .arg("-f")
            .arg(&modelfile_path)
            .output()
            .map_err(|e| OpenFaceError::Io(format!("failed to run ollama create: {e}")))?;
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
        .trim()
        .to_string();
        if !out.status.success() {
            return Err(OpenFaceError::Transfer(format!(
                "ollama create exited with {}: {}",
                out.status,
                if combined.is_empty() { "unknown error" } else { &combined }
            )));
        }
        imported_into_ollama = true;
        if !combined.is_empty() {
            cli_output = Some(combined);
        }
    }

    Ok(OllamaExportResult {
        install_id: install_id.to_string(),
        model_name,
        gguf_path: dst_gguf.to_string_lossy().into_owned(),
        modelfile_path: modelfile_path.to_string_lossy().into_owned(),
        cow_mode,
        ollama_installed,
        imported_into_ollama,
        command_hint,
        cli_output,
    })
}
