//! Lean declarative pack contract (`PackManifestV1`) and shared host-safety primitives
//! for optional Regents Cloak domain packs.
//!
//! Packs depend strictly downward on `cloak-core` and `cloak-pack-sdk` — never on GPUI
//! or `cloak-desktop-service` — so Core Cloak remains small, pure, and compilable with
//! any optional pack disabled.

use serde::Serialize;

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
    use cloak_core::storage::{make_owner_only_dir, reject_symlink_path};
    use std::fs;
    use std::path::Path;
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
}
