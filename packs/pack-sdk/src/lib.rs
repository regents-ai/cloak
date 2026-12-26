//! Lean declarative pack contract (`PackManifestV1`) and shared host-safety primitives
//! for optional Regents Cloak domain packs.
//!
//! Packs depend strictly downward on `cloak-core` and `cloak-pack-sdk` — never on GPUI
//! or `cloak-desktop-service` — so Core Cloak remains small, pure, and compilable with
//! any optional pack disabled.

use serde::Serialize;

pub mod view_model;

/// Schema identifier for version 1 declarative Cloak pack manifests.
pub const PACK_MANIFEST_SCHEMA_V1: &str = "cloak.pack.manifest.v1";

/// Coarse capability flags declared upfront by every optional Cloak pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackCapability {
    LocalFilesystem,
    LocalSubprocess,
    LoopbackHttp,
    TorEgress,
    DirectHttpsEgress,
    McpTools,
    NotebookRuntime,
    StructureViewer,
    ResearchMarketReadOnly,
    EscrowMarket,
    P2pSwarm,
    LocalCompanionSidecar,
    LanDiscovery,
    AccountSync,
}

/// Declarative permission requirement inspected before invoking pack actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PackPermissionSpec {
    pub id: &'static str,
    pub summary: &'static str,
    pub requires_owner_approval: bool,
    pub blocked_in_offline: bool,
    pub requires_tor_in_anon_cloud: bool,
}

/// Declarative user-facing or programmatic action exposed by a pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PackActionSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub summary: &'static str,
    pub mutates_disk: bool,
    pub uses_network: bool,
}

/// MCP tool domain owned or contributed by a pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PackMcpDomainSpec {
    pub domain: &'static str,
    pub tool_prefix: &'static str,
    pub read_only_only: bool,
}

/// UI workbench route binding for a pack (used by Core Cloak shell navigation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PackWorkbenchBinding {
    pub sphere: &'static str,
    pub sub_route: &'static str,
    pub panel_id: &'static str,
    pub display_title: &'static str,
}

/// Optional managed local worker or subprocess runtime owned by a pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PackRuntimeSpec {
    pub runtime_id: &'static str,
    pub pinned_version: &'static str,
    pub install_subdir: &'static str,
    pub loopback_only: bool,
    pub sandbox_profile: &'static str,
}

/// On-disk storage compatibility declaration guaranteeing zero breakage of existing data paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PackStorageCompatibility {
    pub data_subdirs: &'static [&'static str],
    pub journal_files: &'static [&'static str],
    pub preserves_v011_layout: bool,
}

/// Declarative version 1 manifest for an optional Regents Cloak pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PackManifestV1 {
    pub schema: &'static str,
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub summary: &'static str,
    pub capabilities: &'static [PackCapability],
    pub permissions: &'static [PackPermissionSpec],
    pub actions: &'static [PackActionSpec],
    pub mcp_domains: &'static [PackMcpDomainSpec],
    pub workbenches: &'static [PackWorkbenchBinding],
    pub runtimes: &'static [PackRuntimeSpec],
    pub storage: PackStorageCompatibility,
}

impl PackManifestV1 {
    /// Validates basic structural invariants of a static pack manifest.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != PACK_MANIFEST_SCHEMA_V1 {
            return Err(format!(
                "Unsupported pack manifest schema '{}'.",
                self.schema
            ));
        }
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!("Invalid pack id '{}'.", self.id));
        }
        if self.name.is_empty() || self.version.is_empty() {
            return Err(format!("Pack '{}' is missing name or version.", self.id));
        }
        Ok(())
    }

    pub fn has_capability(&self, cap: PackCapability) -> bool {
        self.capabilities.contains(&cap)
    }
}

/// Trait implemented by every compiled-in or dynamically registered Cloak pack.
pub trait CloakPack: Send + Sync {
    fn manifest(&self) -> &'static PackManifestV1;

    /// Returns MCP tool definitions exposed by this pack, if any.
    fn mcp_tools(&self) -> Vec<serde_json::Value> {
        Vec::new()
    }
}

/// Lightweight in-memory registry of active optional packs in a Cloak runtime.
#[derive(Default)]
pub struct PackRegistry {
    packs: Vec<Box<dyn CloakPack>>,
}

impl PackRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, pack: Box<dyn CloakPack>) -> Result<(), String> {
        let manifest = pack.manifest();
        manifest.validate()?;
        if self.packs.iter().any(|p| p.manifest().id == manifest.id) {
            return Err(format!("Pack '{}' is already registered.", manifest.id));
        }
        self.packs.push(pack);
        Ok(())
    }

    pub fn manifests(&self) -> Vec<&'static PackManifestV1> {
        self.packs.iter().map(|p| p.manifest()).collect()
    }

    pub fn find(&self, id: &str) -> Option<&dyn CloakPack> {
        self.packs
            .iter()
            .find(|p| p.manifest().id == id)
            .map(|p| p.as_ref())
    }

    pub fn by_sphere(&self, sphere: &str) -> Vec<&'static PackManifestV1> {
        self.packs
            .iter()
            .map(|p| p.manifest())
            .filter(|m| m.workbenches.iter().any(|wb| wb.sphere == sphere))
            .collect()
    }

    pub fn all_mcp_tools(&self) -> Vec<serde_json::Value> {
        self.packs.iter().flat_map(|p| p.mcp_tools()).collect()
    }
}

/// Shared cross-OS path safety, volatile secret zeroization, and pure text helpers for packs.
pub mod path_safety {
    use cap_std::{ambient_authority, fs::Dir};
    use cloak_core::storage::{
        create_new_owner_only_file, make_owner_only_dir, reject_symlink_path,
    };
    use std::fs;
    use std::io::Write as _;
    use std::path::{Component, Path, PathBuf};
    use std::process::Command;
    use zeroize::Zeroize as _;

    /// Walks every existing prefix of `path` and rejects Windows reparse points (junctions,
    /// mount points, directory symlinks) using `FILE_ATTRIBUTE_REPARSE_POINT` (`0x0400`).
    pub fn reject_windows_reparse_points(path: &Path, message: &str) -> Result<(), String> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;
            use std::path::PathBuf;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            let mut prefix = PathBuf::new();
            for comp in path.components() {
                prefix.push(comp.as_os_str());
                if let Ok(meta) = fs::symlink_metadata(&prefix)
                    && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                {
                    return Err(message.to_owned());
                }
            }
        }
        #[cfg(not(windows))]
        let _ = (path, message);
        Ok(())
    }

    /// Rejects symlinks, parent traversal segments, and Windows reparse points on `path`.
    pub fn check_safe_path(path: &Path, reparse_msg: &str) -> Result<(), String> {
        reject_symlink_path(path).map_err(|e| e.to_string())?;
        reject_windows_reparse_points(path, reparse_msg)
    }

    /// Returns true iff `path` exists, is a regular non-symlink file, and has no symlink/reparse ancestor.
    pub fn is_regular_non_symlink(path: &Path) -> bool {
        check_safe_path(path, "reparse").is_ok()
            && fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
    }

    /// Returns `Ok(false)` if missing, `Err` if a symlink/reparse point is detected, else `Ok(is_file)`.
    pub fn check_optional_regular_file(path: &Path, label: &str) -> Result<bool, String> {
        if fs::symlink_metadata(path).is_err() {
            return Ok(false);
        }
        check_safe_path(path, label).map_err(|e| format!("{label}: {e}"))?;
        Ok(fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file()))
    }

    /// Verifies `path` is a regular file with no symlink or Windows reparse-point components.
    pub fn verify_regular_file(path: &Path, reparse_msg: &str) -> Result<(), String> {
        check_safe_path(path, reparse_msg)?;
        let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err("Choose a regular file.".into());
        }
        Ok(())
    }

    /// Ensures `path` exists as an owner-only directory after rejecting symlinks and reparse points.
    pub fn ensure_owner_dir(path: &Path, reparse_msg: &str) -> Result<(), String> {
        check_safe_path(path, reparse_msg)?;
        make_owner_only_dir(path).map_err(|e| e.to_string())
    }

    /// Zeroizes secret string bytes in memory and clears the string length to zero.
    pub fn wipe_secret_string(secret: &mut String) {
        secret.zeroize();
    }

    /// Zeroizes a mutable secret byte buffer in place.
    pub fn wipe_bytes(buf: &mut [u8]) {
        buf.zeroize();
    }

    /// Lexically resolves `.` and `..` while rejecting symlinks before every `..` pop.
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
                    reject_symlink_path(&clean).map_err(|e| e.to_string())?;
                    let is_real_dir = fs::symlink_metadata(&clean)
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
        check_safe_path(&clean, "Refusing Windows reparse point in path.")?;
        Ok(clean)
    }

    /// Opens a capability-scoped `cap_std::fs::Dir` after rejecting symlinks and Windows reparse points.
    pub fn open_non_symlink_dir(path: &Path, err_msg: &str) -> Result<Dir, String> {
        check_safe_path(path, err_msg).map_err(|_| err_msg.to_owned())?;
        let canon = path.canonicalize().map_err(|_| err_msg.to_owned())?;
        Dir::open_ambient_dir(&canon, ambient_authority()).map_err(|_| err_msg.to_owned())
    }

    /// Ensures a non-symlink owner-only config file exists with `template` and runs a reveal command.
    pub fn prepare_and_reveal_file(
        path: &Path,
        template: &[u8],
        reveal_cmd: Option<(&str, Vec<std::ffi::OsString>)>,
        fixture_mode: bool,
        fixture_runner: Option<fn(&Command) -> bool>,
    ) -> String {
        let prepare = || -> std::io::Result<()> {
            reject_symlink_path(path)?;
            if !path.try_exists()? {
                if let Some(parent) = path.parent() {
                    make_owner_only_dir(parent)?;
                }
                create_new_owner_only_file(path)?.write_all(template)?;
            }
            Ok(())
        };
        if !path.is_absolute()
            || reject_windows_reparse_points(path, "reparse").is_err()
            || prepare().is_err()
            || !path.is_file()
        {
            return format!("Check file permissions and try again. {}", path.display());
        }
        let run = |cmd: &mut Command| {
            if fixture_mode {
                fixture_runner.is_some_and(|reveal| reveal(cmd))
            } else {
                cmd.status().is_ok_and(|s| s.success())
            }
        };
        let opened = reveal_cmd.is_some_and(|(program, args)| {
            let mut cmd = Command::new(program);
            cmd.args(args);
            run(&mut cmd)
        });
        if opened {
            path.display().to_string()
        } else {
            format!(
                "Couldn’t show the file. Open this path or try again. {}",
                path.display()
            )
        }
    }

    /// Truncates `text` at a safe Unicode char boundary with an ellipsis if it exceeds `max_chars`.
    pub fn end_truncate(text: &str, max_chars: usize) -> String {
        if text.chars().count() <= max_chars {
            return text.to_owned();
        }
        if max_chars <= 1 {
            return "…".to_owned();
        }
        let mut out: String = text.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }

    /// Truncates the middle of a long path or identifier cleanly on Unicode char boundaries.
    pub fn middle_truncate(text: &str, max_chars: usize) -> String {
        let chars: Vec<char> = text.chars().collect();
        if chars.len() <= max_chars {
            return text.to_owned();
        }
        if max_chars <= 3 {
            return "…".to_owned();
        }
        let keep = max_chars - 1;
        let left = keep / 2;
        let right = keep - left;
        let mut out = String::with_capacity(max_chars + 2);
        out.extend(&chars[..left]);
        out.push('…');
        out.extend(&chars[chars.len() - right..]);
        out
    }

    /// Formats an unsigned integer with ASCII comma thousands separators.
    pub fn format_thousands(n: u64) -> String {
        let s = n.to_string();
        let bytes = s.as_bytes();
        let mut out = String::with_capacity(bytes.len() + bytes.len() / 3);
        for (i, &b) in bytes.iter().enumerate() {
            if i > 0 && (bytes.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(b as char);
        }
        out
    }

    /// Formats a count with singular/plural noun.
    pub fn plural(n: usize, singular: &str, plural: &str) -> String {
        if n == 1 {
            format!("1 {singular}")
        } else {
            format!("{} {plural}", format_thousands(n as u64))
        }
    }

    /// Keep two decimal places for whole cents and show exact sub-cent prices.
    pub fn format_usd_micros(micro_usd: u64) -> String {
        let dollars = format_thousands(micro_usd / 1_000_000);
        let fraction = format!("{:06}", micro_usd % 1_000_000);
        let digits = fraction.trim_end_matches('0').len().max(2);
        format!("${dollars}.{}", &fraction[..digits])
    }

    /// Formats a byte count into human-readable binary units (`B`, `KB`, `MB`, `GB`, `TB`).
    pub fn format_bytes(bytes: u64) -> String {
        const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
        let mut val = bytes as f64;
        let mut idx = 0;
        while val >= 1024.0 && idx + 1 < UNITS.len() {
            val /= 1024.0;
            idx += 1;
        }
        if idx == 0 {
            format!("{bytes} B")
        } else {
            format!("{val:.1} {}", UNITS[idx])
        }
    }

    /// Generic ternary selector shared across pack view-models (avoids per-file `fn pick`).
    #[inline]
    pub fn pick<T>(cond: bool, yes: T, no: T) -> T {
        if cond { yes } else { no }
    }

    /// Converts a Rust enum/identifier name (PascalCase or snake_case) into clean title-case prose
    /// so public UI never displays raw `{:?}` debug strings.
    pub fn humanize_debug_enum(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len() + 4);
        let mut prev_lower_or_digit = false;
        for ch in raw.trim().chars() {
            if ch == '_' || ch == '-' {
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
                prev_lower_or_digit = false;
                continue;
            }
            if ch.is_ascii_uppercase() && prev_lower_or_digit && !out.ends_with(' ') {
                out.push(' ');
            }
            if out.is_empty() {
                out.extend(ch.to_uppercase());
            } else {
                out.extend(ch.to_lowercase());
            }
            prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
        out
    }
}

/// Compact read-only JSON field accessors shared across optional Cloak packs and shells.
pub mod json_util {
    use serde_json::Value;

    static EMPTY_SLICE: &[Value] = &[];

    pub fn obj<'a>(v: &'a Value, k: &str) -> &'a Value {
        v.get(k).unwrap_or(&Value::Null)
    }

    pub fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
        v.get(k)
            .and_then(Value::as_array)
            .map_or(EMPTY_SLICE, Vec::as_slice)
    }

    pub fn js(v: &Value, k: &str) -> Option<String> {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }

    pub fn jb(v: &Value, k: &str) -> bool {
        v.get(k).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn ju(v: &Value, k: &str) -> Option<u64> {
        v.get(k).and_then(Value::as_u64)
    }

    pub fn jf(v: &Value, k: &str) -> Option<f64> {
        v.get(k).and_then(Value::as_f64).filter(|f| f.is_finite())
    }

    pub fn vs(v: &Value, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| js(v, k))
    }

    pub fn vb(v: &Value, keys: &[&str]) -> Option<bool> {
        keys.iter().find_map(|k| v.get(*k).and_then(Value::as_bool))
    }

    pub fn vu(v: &Value, keys: &[&str]) -> Option<u64> {
        keys.iter().find_map(|k| ju(v, k))
    }

    pub fn text_or(v: &Value, k: &str, fallback: &str) -> String {
        js(v, k).unwrap_or_else(|| fallback.to_owned())
    }
}
