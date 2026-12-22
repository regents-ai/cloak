//! Optional Regents Cloak `science-notebooks` pack (Wave 3A pilot).
//!
//! Owns the non-UI runtime engines for:
//! - `Work -> Bio & Molecule`: BioEmu2-MLX Seatbelt/subprocess installer & offline sampler
//!   (`bio_runner`) plus bounded offline PDB/mmCIF/XYZ structure parsing & geometry (`structure`).
//! - `Local -> Notebooks (marimo)`: executable discovery, loopback port allocation, `/health`
//!   probing, isolated venv installer, token-redacting log pipes, posture & mutation helpers,
//!   and the managed loopback session lifecycle engine (`marimo_runtime`).
//!
//! Core Cloak GPUI panels (`bio_panel.rs`, `bio_viewer.rs`, `local/notebooks.rs`) stay pure
//! presentation/state shells that delegate into this pack when enabled and degrade cleanly when
//! the pack feature is disabled.

pub mod bio_runner;
pub mod marimo_runtime;
pub mod structure;

use cloak_core::notebooks::{PINNED_MARIMO_VERSION, notebook_mcp_tool_definitions};
use cloak_core::science::science_mcp_tool_definitions;
use cloak_pack_sdk::{
    CloakPack, PACK_MANIFEST_SCHEMA_V1, PackActionSpec, PackCapability, PackManifestV1,
    PackMcpDomainSpec, PackPermissionSpec, PackRuntimeSpec, PackStorageCompatibility,
    PackWorkbenchBinding,
};

pub const SCIENCE_NOTEBOOKS_MANIFEST: PackManifestV1 = PackManifestV1 {
    schema: PACK_MANIFEST_SCHEMA_V1,
    id: "science-notebooks",
    name: "Science & Notebooks",
    version: "0.12.0",
    summary: "Local Bio & Molecule workbench (BioEmu2-MLX runner + offline 3D structure viewer) \
              and managed loopback marimo notebooks.",
    capabilities: &[
        PackCapability::LocalFilesystem,
        PackCapability::LocalSubprocess,
        PackCapability::LoopbackHttp,
        PackCapability::TorEgress,
        PackCapability::McpTools,
        PackCapability::NotebookRuntime,
        PackCapability::StructureViewer,
    ],
    permissions: &[
        PackPermissionSpec {
            id: "science.bioemu2_install",
            summary: "Download pinned BioEmu2-MLX source and SHA-256 verified weights into packs/bioemu2-mlx.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
        PackPermissionSpec {
            id: "science.bioemu2_sample",
            summary: "Run local BioEmu2-MLX conformational sampling strictly with network access disabled.",
            requires_owner_approval: false,
            blocked_in_offline: false,
            requires_tor_in_anon_cloud: false,
        },
        PackPermissionSpec {
            id: "notebooks.marimo_install",
            summary: "Install pinned marimo into Cloak's isolated local Python venv under packs/notebooks/.venv.",
            requires_owner_approval: true,
            blocked_in_offline: true,
            requires_tor_in_anon_cloud: true,
        },
        PackPermissionSpec {
            id: "notebooks.marimo_session",
            summary: "Launch a supervised loopback-only (127.0.0.1) marimo session for an approved notebook.",
            requires_owner_approval: true,
            blocked_in_offline: false,
            requires_tor_in_anon_cloud: false,
        },
    ],
    actions: &[
        PackActionSpec {
            id: "science.bioemu2.install",
            label: "Install BioEmu2-MLX",
            summary: "Install pinned BioEmu2-MLX checkout, venv, and SHA-256 verified weights.",
            mutates_disk: true,
            uses_network: true,
        },
        PackActionSpec {
            id: "science.bioemu2.sample",
            label: "Run Local Sampling",
            summary: "Sample protein conformations offline inside a deny-network sandbox.",
            mutates_disk: true,
            uses_network: false,
        },
        PackActionSpec {
            id: "science.structure.load",
            label: "Inspect 3D Structure",
            summary: "Parse a local .pdb, .cif, .mmcif, or .xyz file offline (16 MiB cap).",
            mutates_disk: false,
            uses_network: false,
        },
        PackActionSpec {
            id: "notebooks.marimo.start",
            label: "Start Loopback marimo Session",
            summary: "Start a supervised loopback marimo server with an ephemeral session token.",
            mutates_disk: true,
            uses_network: false,
        },
        PackActionSpec {
            id: "notebooks.import",
            label: "Import Local Notebook",
            summary: "Import a regular local .ipynb or .py file into the local notebook library.",
            mutates_disk: true,
            uses_network: false,
        },
    ],
    mcp_domains: &[
        PackMcpDomainSpec {
            domain: "science",
            tool_prefix: "cloak_science_",
            read_only_only: false,
        },
        PackMcpDomainSpec {
            domain: "notebooks",
            tool_prefix: "cloak_notebook_",
            read_only_only: false,
        },
    ],
    workbenches: &[
        PackWorkbenchBinding {
            sphere: "work",
            sub_route: "bio",
            panel_id: "work-bio-panel",
            display_title: "Bio & Molecule",
        },
        PackWorkbenchBinding {
            sphere: "local",
            sub_route: "notebooks",
            panel_id: "local-notebooks-page",
            display_title: "Notebooks (marimo)",
        },
    ],
    runtimes: &[
        PackRuntimeSpec {
            runtime_id: "bioemu2-mlx",
            pinned_version: bio_runner::BIOEMU2_REVISION,
            install_subdir: "packs/bioemu2-mlx",
            loopback_only: true,
            sandbox_profile: "macos-seatbelt-deny-network",
        },
        PackRuntimeSpec {
            runtime_id: "marimo",
            pinned_version: PINNED_MARIMO_VERSION,
            install_subdir: "packs/notebooks/.venv",
            loopback_only: true,
            sandbox_profile: "loopback-127.0.0.1-env-clear",
        },
    ],
    storage: PackStorageCompatibility {
        data_subdirs: &[
            "packs/bioemu2-mlx",
            "packs/notebooks",
            "science",
            "science/bioemu2-runs",
            "notebooks",
        ],
        journal_files: &[
            "science/config.json",
            "science/staged-uploads.json",
            "notebooks/index.json",
        ],
        preserves_v011_layout: true,
    },
};

/// Declarative pack wrapper for Science (Bio & Molecule) + Notebooks (marimo).
#[derive(Debug, Default, Clone, Copy)]
pub struct ScienceNotebooksPack;

impl CloakPack for ScienceNotebooksPack {
    fn manifest(&self) -> &'static PackManifestV1 {
        &SCIENCE_NOTEBOOKS_MANIFEST
    }

    fn mcp_tools(&self) -> Vec<serde_json::Value> {
        let mut tools = science_mcp_tool_definitions();
        tools.extend(notebook_mcp_tool_definitions());
        tools
    }
}
