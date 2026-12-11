//! Sidecar binary resolution and integrity verification (P0-4).
//!
//! Security invariants:
//! - In release builds (`#[cfg(not(debug_assertions))]`), sidecars (`cloak-near`,
//!   `cloak-sender`, `cloak-handoff`, `tor`, `llama-server`) are resolved ONLY from
//!   signed install directories adjacent to `current_exe()`. Environment variable
//!   overrides, CWD/parent-directory walks, and `PATH` lookups are strictly gated
//!   behind `#[cfg(debug_assertions)]`.
//! - When a bundled `manifest.json` is present adjacent to `current_exe()`, every
//!   sidecar is verified by constant-time SHA-256 comparison against the manifest
//!   before spawning (failing closed on hash mismatch, unpinned binary, or tampered
//!   manifest JSON).
//! - On Windows release builds, sidecars are also verified via `WinVerifyTrust`
//!   (`WINTRUST_ACTION_GENERIC_VERIFY_V2`, offline-safe `WTD_REVOKE_NONE` so no
//!   clearnet OCSP/CRL traffic leaks) before spawning. The rule applies once the
//!   running program is itself Authenticode-signed: while `WinVerifyTrust` reports
//!   no signature at all on `current_exe()` (`TRUST_E_NOSIGNATURE`, the unsigned
//!   betas), the program cannot vouch for its sidecars and the check is skipped.
//!   Every other answer, an unreadable `current_exe()` included, keeps it on.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use thiserror::Error;

use crate::state::constant_time_eq;
use crate::trust_bundle::sha256_file_hex;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SidecarIntegrityError {
    #[error("sidecar binary not found at {}", .0.display())]
    MissingBinary(PathBuf),
    #[error("sidecar manifest is unreadable or tampered: {0}")]
    ManifestTampered(String),
    #[error("sidecar binary '{0}' is not pinned in bundled manifest.json")]
    UnpinnedBinary(String),
    #[error("sidecar SHA-256 mismatch for '{binary}': expected {expected}, got {actual}")]
    HashMismatch {
        binary: String,
        expected: String,
        actual: String,
    },
    #[error("Windows Authenticode verification failed: {0}")]
    AuthenticodeInvalid(String),
    #[error("failed reading sidecar binary: {0}")]
    Io(String),
}

/// Returns a dev-only binary override path from `env_var`.
///
/// Strictly compiled out (always `None`) in release builds (`not(debug_assertions)`).
pub fn env_override_binary(env_var: &str) -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    {
        if let Ok(explicit) = std::env::var(env_var) {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = env_var;
        None
    }
}

/// Resolves a sidecar binary path with explicit `release_mode` control (enabling unit tests
/// to exercise release-mode restriction even when `cargo test` runs with `debug_assertions`).
#[allow(clippy::too_many_arguments)]
pub fn resolve_sidecar_path(
    exe_path: Option<&Path>,
    env_override: Option<&Path>,
    cwd: Option<&Path>,
    path_var: Option<&OsStr>,
    bin_names: &[&str],
    install_rel_dirs: &[&str],
    dev_cwd_rel_dirs: &[&str],
    allow_path_lookup: bool,
    release_mode: bool,
) -> Option<PathBuf> {
    // 1. Explicit env override is strictly debug-only.
    if !release_mode
        && let Some(explicit) = env_override
        && explicit.is_file()
    {
        return Some(explicit.to_path_buf());
    }

    // 2. Signed install directories strictly adjacent to current_exe().
    if let Some(parent) = exe_path.and_then(Path::parent) {
        for name in bin_names {
            for rel in install_rel_dirs {
                let candidate = if rel.is_empty() {
                    parent.join(name)
                } else {
                    parent.join(rel).join(name)
                };
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    // In release builds, NEVER walk CWD, parent dirs, or PATH.
    if release_mode {
        return None;
    }

    // 3. Debug-only CWD / exe parent tree walk (up to 6 levels).
    if !dev_cwd_rel_dirs.is_empty() {
        let mut roots = Vec::new();
        if let Some(c) = cwd {
            roots.push(c.to_path_buf());
        }
        if let Some(p) = exe_path.and_then(Path::parent) {
            roots.push(p.to_path_buf());
        }
        for mut dir in roots {
            for _ in 0..6 {
                for rel in dev_cwd_rel_dirs {
                    for name in bin_names {
                        let candidate = if rel.is_empty() {
                            dir.join(name)
                        } else {
                            dir.join(rel).join(name)
                        };
                        if candidate.is_file() {
                            return Some(candidate);
                        }
                    }
                }
                if !dir.pop() {
                    break;
                }
            }
        }
    }

    // 4. Debug-only PATH lookup.
    if allow_path_lookup
        && let Some(pv) = path_var
    {
        for dir in std::env::split_paths(pv) {
            for name in bin_names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

/// Locates a bundled `manifest.json` adjacent to `exe_path`.
pub fn locate_bundled_manifest(exe_path: Option<&Path>) -> Option<PathBuf> {
    let parent = exe_path?.parent()?;
    #[cfg(target_os = "macos")]
    let rels: &[&str] = &["manifest.json", "../Resources/manifest.json"];
    #[cfg(target_os = "linux")]
    let rels: &[&str] = &[
        "manifest.json",
        "../lib/Regents Cloak/manifest.json",
        "../lib/regents-cloak/manifest.json",
    ];
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let rels: &[&str] = &["manifest.json"];

    for rel in rels {
        let p = parent.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn normalize_rel_path(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_ascii_lowercase()
}

fn extract_manifest_pins(root: &Value) -> Result<Vec<(String, String)>, SidecarIntegrityError> {
    let obj = root
        .as_object()
        .ok_or_else(|| SidecarIntegrityError::ManifestTampered("manifest root is not a JSON object".into()))?;
    let mut entries = Vec::new();
    let mut found_section = false;

    if let Some(pins_val) = obj.get("pins") {
        found_section = true;
        let arr = pins_val
            .as_array()
            .ok_or_else(|| SidecarIntegrityError::ManifestTampered("'pins' must be an array".into()))?;
        for item in arr {
            let path = item
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| SidecarIntegrityError::ManifestTampered("pin entry missing string 'path'".into()))?;
            let sha = item
                .get("sha256")
                .and_then(Value::as_str)
                .map(str::trim)
                .ok_or_else(|| SidecarIntegrityError::ManifestTampered("pin entry missing string 'sha256'".into()))?;
            if !is_valid_sha256_hex(sha) {
                return Err(SidecarIntegrityError::ManifestTampered(format!(
                    "pin entry '{path}' has invalid sha256 digest"
                )));
            }
            entries.push((normalize_rel_path(path), sha.to_ascii_lowercase()));
        }
    }

    for section in ["sidecars", "binaries", "files"] {
        if let Some(map_val) = obj.get(section) {
            found_section = true;
            let map = map_val.as_object().ok_or_else(|| {
                SidecarIntegrityError::ManifestTampered(format!("'{section}' must be a JSON object"))
            })?;
            for (k, v) in map {
                let sha = match v {
                    Value::String(s) => s.trim(),
                    Value::Object(o) => o
                        .get("sha256")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .ok_or_else(|| {
                            SidecarIntegrityError::ManifestTampered(format!(
                                "entry '{k}' in '{section}' missing 'sha256'"
                            ))
                        })?,
                    _ => {
                        return Err(SidecarIntegrityError::ManifestTampered(format!(
                            "entry '{k}' in '{section}' has unsupported type"
                        )));
                    }
                };
                if !is_valid_sha256_hex(sha) {
                    return Err(SidecarIntegrityError::ManifestTampered(format!(
                        "entry '{k}' in '{section}' has invalid sha256 digest"
                    )));
                }
                entries.push((normalize_rel_path(k), sha.to_ascii_lowercase()));
            }
        }
    }

    if !found_section {
        return Err(SidecarIntegrityError::ManifestTampered(
            "manifest.json contains no pins/sidecars/binaries/files section".into(),
        ));
    }

    Ok(entries)
}

/// Verifies `binary`'s SHA-256 digest against the given `manifest_path` in constant time.
/// Fails closed if `manifest_path` is unreadable/tampered, `binary` is unpinned, or the hash mismatches.
pub fn verify_sidecar_against_manifest(
    binary: &Path,
    manifest_path: &Path,
) -> Result<(), SidecarIntegrityError> {
    if !binary.is_file() {
        return Err(SidecarIntegrityError::MissingBinary(binary.to_path_buf()));
    }
    let raw = fs::read(manifest_path)
        .map_err(|e| SidecarIntegrityError::ManifestTampered(format!("read {}: {e}", manifest_path.display())))?;
    let parsed: Value = serde_json::from_slice(&raw)
        .map_err(|e| SidecarIntegrityError::ManifestTampered(format!("parse {}: {e}", manifest_path.display())))?;
    let pins = extract_manifest_pins(&parsed)?;

    let file_name = binary
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| SidecarIntegrityError::UnpinnedBinary(binary.display().to_string()))?;
    let stem = file_name.strip_suffix(".exe").unwrap_or(&file_name);
    let binary_norm = normalize_rel_path(&binary.to_string_lossy());

    // Prefer exact relative-path suffix match, then exact filename, then .exe-stripped stem.
    let matched = pins
        .iter()
        .find(|(pin_path, _)| {
            binary_norm == *pin_path || binary_norm.ends_with(&format!("/{pin_path}"))
        })
        .or_else(|| {
            pins.iter().find(|(pin_path, _)| {
                let pin_base = pin_path.rsplit('/').next().unwrap_or(pin_path);
                pin_base == file_name || pin_base.strip_suffix(".exe").unwrap_or(pin_base) == stem
            })
        });

    let (_, expected_sha) = matched.ok_or_else(|| SidecarIntegrityError::UnpinnedBinary(file_name.clone()))?;
    let actual_sha = sha256_file_hex(binary)
        .map_err(|e| SidecarIntegrityError::Io(format!("{}: {e}", binary.display())))?
        .to_ascii_lowercase();

    if !constant_time_eq(actual_sha.as_bytes(), expected_sha.as_bytes()) {
        return Err(SidecarIntegrityError::HashMismatch {
            binary: file_name,
            expected: expected_sha.clone(),
            actual: actual_sha,
        });
    }
    Ok(())
}

/// Verifies a sidecar binary before spawning:
/// 1. Ensures the binary exists on disk.
/// 2. If a bundled `manifest.json` exists adjacent to `current_exe()`, verifies the SHA-256 hash
///    fail-closed (rejecting tampered manifests, unpinned binaries, and hash mismatches).
/// 3. On Windows release builds, verifies the binary's Authenticode signature via `WinVerifyTrust`,
///    unless the running program itself carries no signature at all.
pub fn verify_sidecar_before_spawn(binary: &Path) -> Result<(), SidecarIntegrityError> {
    if !binary.is_file() {
        return Err(SidecarIntegrityError::MissingBinary(binary.to_path_buf()));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(manifest) = locate_bundled_manifest(Some(&exe))
    {
        verify_sidecar_against_manifest(binary, &manifest)?;
    }
    #[cfg(windows)]
    {
        let app_unsigned = || std::env::current_exe().is_ok_and(|exe| carries_no_signature(&exe));
        if cfg!(not(debug_assertions)) && !app_unsigned() {
            verify_windows_authenticode(binary)?;
        }
    }
    Ok(())
}

/// `WinVerifyTrust` status for a file that carries no signature at all.
#[cfg(windows)]
const TRUST_E_NOSIGNATURE: i32 = 0x800B_0100_u32 as i32;

/// True only when Windows reports that `file` carries no signature at all. A signature
/// that is present but broken, untrusted or expired is not "no signature".
#[cfg(windows)]
fn carries_no_signature(file: &Path) -> bool {
    matches!(win_verify_trust_status(file), Ok(TRUST_E_NOSIGNATURE))
}

#[cfg(windows)]
pub fn verify_windows_authenticode(binary: &Path) -> Result<(), SidecarIntegrityError> {
    match win_verify_trust_status(binary)? {
        0 => Ok(()),
        status => Err(SidecarIntegrityError::AuthenticodeInvalid(format!(
            "WinVerifyTrust rejected {} (status 0x{:08x})",
            binary.display(),
            status as u32
        ))),
    }
}

/// Raw `WinVerifyTrust` status for `file`: `0` for a valid trusted signature.
#[cfg(windows)]
fn win_verify_trust_status(file: &Path) -> Result<i32, SidecarIntegrityError> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct WinTrustFileInfo {
        cb_struct: u32,
        pcwsz_file_path: *const u16,
        h_file: *mut c_void,
        pg_known_subject: *const Guid,
    }

    #[repr(C)]
    struct WinTrustData {
        cb_struct: u32,
        p_policy_callback_data: *mut c_void,
        p_sip_client_data: *mut c_void,
        dw_ui_choice: u32,
        fdw_revocation_checks: u32,
        dw_union_choice: u32,
        p_file: *mut WinTrustFileInfo,
        dw_state_action: u32,
        h_wvt_state_data: *mut c_void,
        pwsz_url_reference: *const u16,
        dw_prov_flags: u32,
        dw_ui_context: u32,
        p_signature_settings: *mut c_void,
    }

    type WinVerifyTrustFn = unsafe extern "system" fn(*mut c_void, *mut Guid, *mut c_void) -> i32;

    const WTD_UI_NONE: u32 = 2;
    const WTD_REVOKE_NONE: u32 = 0;
    const WTD_CHOICE_FILE: u32 = 1;
    const WTD_STATEACTION_VERIFY: u32 = 1;
    const WTD_STATEACTION_CLOSE: u32 = 2;
    const WTD_CACHE_ONLY_URL_RETRIEVAL: u32 = 0x0000_1000;

    // WINTRUST_ACTION_GENERIC_VERIFY_V2 = {00AAC56B-CD44-11d0-8CC2-00C04FC295EE}
    let mut action_guid = Guid {
        data1: 0x00AA_C56B,
        data2: 0xCD44,
        data3: 0x11d0,
        data4: [0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE],
    };

    let dll_name: Vec<u16> = "wintrust.dll\0".encode_utf16().collect();
    let lib = unsafe { LoadLibraryW(dll_name.as_ptr()) };
    if lib.is_null() {
        return Err(SidecarIntegrityError::AuthenticodeInvalid(
            "unable to load wintrust.dll".into(),
        ));
    }

    let proc = unsafe { GetProcAddress(lib, c"WinVerifyTrust".as_ptr().cast()) };
    let Some(proc) = proc else {
        unsafe { FreeLibrary(lib) };
        return Err(SidecarIntegrityError::AuthenticodeInvalid(
            "WinVerifyTrust symbol unavailable".into(),
        ));
    };
    let win_verify_trust: WinVerifyTrustFn = unsafe { std::mem::transmute(proc) };

    let wide_path: Vec<u16> = file.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut file_info = WinTrustFileInfo {
        cb_struct: size_of::<WinTrustFileInfo>() as u32,
        pcwsz_file_path: wide_path.as_ptr(),
        h_file: ptr::null_mut(),
        pg_known_subject: ptr::null(),
    };
    let mut trust_data = WinTrustData {
        cb_struct: size_of::<WinTrustData>() as u32,
        p_policy_callback_data: ptr::null_mut(),
        p_sip_client_data: ptr::null_mut(),
        dw_ui_choice: WTD_UI_NONE,
        fdw_revocation_checks: WTD_REVOKE_NONE,
        dw_union_choice: WTD_CHOICE_FILE,
        p_file: &mut file_info,
        dw_state_action: WTD_STATEACTION_VERIFY,
        h_wvt_state_data: ptr::null_mut(),
        pwsz_url_reference: ptr::null(),
        dw_prov_flags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        dw_ui_context: 0,
        p_signature_settings: ptr::null_mut(),
    };

    let invalid_hwnd = (-1isize) as *mut c_void;
    let status = unsafe {
        win_verify_trust(
            invalid_hwnd,
            &mut action_guid,
            (&mut trust_data as *mut WinTrustData).cast(),
        )
    };

    trust_data.dw_state_action = WTD_STATEACTION_CLOSE;
    unsafe {
        let _ = win_verify_trust(
            invalid_hwnd,
            &mut action_guid,
            (&mut trust_data as *mut WinTrustData).cast(),
        );
        FreeLibrary(lib);
    }

    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trust_bundle::sha256_hex;
    use serde_json::json;

    #[test]
    fn release_mode_rejects_env_cwd_and_path_overrides_and_only_uses_exe_install_dir() {
        let dir = tempfile::tempdir().unwrap();
        let install_dir = dir.path().join("install");
        let exe = install_dir.join("cloak");
        let env_dir = dir.path().join("env_evil");
        let cwd_dir = dir.path().join("cwd_evil");
        let path_dir = dir.path().join("path_evil");
        fs::create_dir_all(&install_dir).unwrap();
        fs::create_dir_all(&env_dir).unwrap();
        fs::create_dir_all(cwd_dir.join("guest/sender/target/release")).unwrap();
        fs::create_dir_all(&path_dir).unwrap();
        fs::write(&exe, b"main-exe").unwrap();

        let env_bin = env_dir.join("cloak-sender");
        let cwd_bin = cwd_dir.join("guest/sender/target/release/cloak-sender");
        let path_bin = path_dir.join("cloak-sender");
        fs::write(&env_bin, b"evil-env").unwrap();
        fs::write(&cwd_bin, b"evil-cwd").unwrap();
        fs::write(&path_bin, b"evil-path").unwrap();

        let path_os = std::env::join_paths([&path_dir]).unwrap();

        // Release mode MUST refuse env, CWD, and PATH when binary is absent from install_dir.
        let none_in_release = resolve_sidecar_path(
            Some(&exe),
            Some(&env_bin),
            Some(&cwd_dir),
            Some(&path_os),
            &["cloak-sender"],
            &["binaries", ""],
            &["guest/sender/target/release"],
            true,
            true,
        );
        assert_eq!(none_in_release, None);

        // Debug mode allows env override first.
        let debug_env = resolve_sidecar_path(
            Some(&exe),
            Some(&env_bin),
            Some(&cwd_dir),
            Some(&path_os),
            &["cloak-sender"],
            &["binaries", ""],
            &["guest/sender/target/release"],
            true,
            false,
        );
        assert_eq!(debug_env, Some(env_bin.clone()));

        // Debug mode without env falls back to CWD/PATH.
        let debug_cwd = resolve_sidecar_path(
            Some(&exe),
            None,
            Some(&cwd_dir),
            Some(&path_os),
            &["cloak-sender"],
            &["binaries", ""],
            &["guest/sender/target/release"],
            true,
            false,
        );
        assert_eq!(debug_cwd, Some(cwd_bin));

        // Release mode resolves ONLY from the signed install directory adjacent to current_exe().
        fs::create_dir_all(install_dir.join("binaries")).unwrap();
        let bundled = install_dir.join("binaries/cloak-sender");
        fs::write(&bundled, b"legit-signed-sidecar").unwrap();
        let release_found = resolve_sidecar_path(
            Some(&exe),
            Some(&env_bin),
            Some(&cwd_dir),
            Some(&path_os),
            &["cloak-sender"],
            &["binaries", ""],
            &["guest/sender/target/release"],
            true,
            true,
        );
        assert_eq!(release_found, Some(bundled));
    }

    #[test]
    fn sha256_manifest_verification_accepts_valid_and_rejects_tampered_or_unpinned() {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("binaries");
        fs::create_dir_all(&bin_dir).unwrap();
        let sidecar = bin_dir.join("cloak-near");
        let payload = b"legitimate-near-sidecar-bytes";
        fs::write(&sidecar, payload).unwrap();
        let good_hash = sha256_hex(payload);

        let manifest = dir.path().join("manifest.json");
        fs::write(
            &manifest,
            serde_json::to_vec(&json!({
                "pins": [
                    { "part": "near", "path": "binaries/cloak-near", "sha256": good_hash }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        // Valid hash passes.
        assert!(verify_sidecar_against_manifest(&sidecar, &manifest).is_ok());

        // Tampered binary fails closed with HashMismatch.
        fs::write(&sidecar, b"tampered-near-sidecar-bytes").unwrap();
        let err = verify_sidecar_against_manifest(&sidecar, &manifest).unwrap_err();
        assert!(matches!(err, SidecarIntegrityError::HashMismatch { .. }));

        // Unpinned binary fails closed with UnpinnedBinary.
        let unpinned = bin_dir.join("cloak-rogue");
        fs::write(&unpinned, b"rogue").unwrap();
        let err_unpinned = verify_sidecar_against_manifest(&unpinned, &manifest).unwrap_err();
        assert!(matches!(err_unpinned, SidecarIntegrityError::UnpinnedBinary(_)));

        // Tampered / malformed manifest JSON fails closed with ManifestTampered.
        fs::write(&manifest, b"{ not valid json").unwrap();
        let err_manifest = verify_sidecar_against_manifest(&sidecar, &manifest).unwrap_err();
        assert!(matches!(err_manifest, SidecarIntegrityError::ManifestTampered(_)));

        // Malformed digest length fails closed with ManifestTampered.
        fs::write(
            &manifest,
            serde_json::to_vec(&json!({ "sidecars": { "cloak-near": "deadbeef" } })).unwrap(),
        )
        .unwrap();
        let err_digest = verify_sidecar_against_manifest(&sidecar, &manifest).unwrap_err();
        assert!(matches!(err_digest, SidecarIntegrityError::ManifestTampered(_)));
    }

    #[cfg(windows)]
    #[test]
    fn windows_reports_an_unsigned_program_as_carrying_no_signature() {
        // This test program is built unsigned, like the Windows betas.
        let exe = std::env::current_exe().unwrap();
        assert!(carries_no_signature(&exe));
        assert!(matches!(
            verify_windows_authenticode(&exe),
            Err(SidecarIntegrityError::AuthenticodeInvalid(_))
        ));
    }
}
