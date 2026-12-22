//! Local workspace row structs and dev-only `/break-ui` stress datasets (feature-gated).

use crate::spheres::local::catalog::{CategorizedOfflinePack, LocalModelEntry};
use cloak_core::pqc_audit::PqcAuditReport;
use cloak_ui_kit::BreakUiMode;

pub(crate) const WORST_LONG_NAME: &str = cloak_ui_kit::BreakUiHarness::WORST_NAME;

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
pub(crate) const WORST_REPO_ID: &str =
    "northwind-holdings-research/DeepSeek-V4.1-Flash-1214-Distilled-GGUF-Q4_K_XL-v2.0.3-rev9f8e";

#[derive(Debug, Clone)]
pub(crate) struct SwarmCatalogRow {
    pub id: String,
    pub repo_id: String,
    pub revision: String,
    pub size_label: String,
    pub seeders: u32,
    pub witness_verified: bool,
    pub health_label: String,
    pub source_url: String,
}

#[derive(Debug, Clone)]
pub(crate) struct RagHitRow {
    pub id: String,
    pub rel_path: String,
    pub citation: String,
    pub snippet: String,
    pub tags: String,
}

#[derive(Debug, Clone)]
pub(crate) struct BenchmarkReceiptRow {
    pub id: String,
    pub model_name: String,
    pub suite: String,
    pub headline: String,
    pub sha256_short: String,
    pub submitted: bool,
    pub verified_signature: bool,
    pub evidence_tier: String,
    pub signer_key_short: Option<String>,
    pub permalink: Option<String>,
    pub is_live: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct LocalInboxEntry {
    pub id: String,
    pub title: String,
    pub preview: String,
    pub content: String,
    pub source_label: String,
    pub status: &'static str,
    pub created_at: String,
    pub promoted: bool,
    pub promoted_to: Vec<String>,
    pub is_live: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SnapshotRow {
    pub id: String,
    pub kind: &'static str,
    pub label: String,
    pub sha256_short: String,
    pub created_at: String,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct MediaItemRow {
    pub id: String,
    pub filename: String,
    pub kind: &'static str,
    pub summary: String,
    pub size_bytes: u64,
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn apply_models_break_ui(
    live: Vec<LocalModelEntry>,
    _: BreakUiMode,
) -> Vec<LocalModelEntry> {
    live
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn swarm_rows_for_mode(_: BreakUiMode) -> Vec<SwarmCatalogRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn rag_hits_for_mode(_: BreakUiMode) -> Vec<RagHitRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn benchmark_receipts_for_mode(
    live: &[BenchmarkReceiptRow],
    _: BreakUiMode,
) -> Vec<BenchmarkReceiptRow> {
    live.to_vec()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn inbox_items_for_mode(
    live: &[LocalInboxEntry],
    _: BreakUiMode,
) -> Vec<LocalInboxEntry> {
    live.to_vec()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn snapshots_for_mode(live: &[SnapshotRow], _: BreakUiMode) -> Vec<SnapshotRow> {
    live.to_vec()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn media_items_for_mode(_: BreakUiMode) -> Vec<MediaItemRow> {
    Vec::new()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn pqc_report_for_mode(
    live: Option<PqcAuditReport>,
    _: BreakUiMode,
) -> Option<PqcAuditReport> {
    live
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn websites_for_mode(
    live: &[(String, String, String)],
    _: BreakUiMode,
) -> Vec<(String, String, String)> {
    live.to_vec()
}
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
pub(crate) fn apply_packs_break_ui(
    live: Vec<CategorizedOfflinePack>,
    _: BreakUiMode,
) -> Vec<CategorizedOfflinePack> {
    live
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
mod fixtures {
    use cloak_ui_kit::{BreakUiHarness, Format};
    const WORST_EMAIL: &str = BreakUiHarness::WORST_EMAIL;
    const WORST_ZWJ_EMOJI: &str = BreakUiHarness::WORST_ZWJ_EMOJI;
    const WORST_VIETNAMESE: &str = BreakUiHarness::WORST_VIETNAMESE;
    const WORST_SUFFIX_NAME: &str = BreakUiHarness::WORST_SUFFIX_NAME;
    const WORST_MARKUP: &str = BreakUiHarness::WORST_MARKUP;
    const WORST_MULTILINE: &str = BreakUiHarness::WORST_MULTILINE;

    use super::*;
    use crate::spheres::local::catalog::{
        ModelCategoryTab, OfflinePackGroup, uses_external_decision_runtime,
    };
    use cloak_core::pqc_audit::{PqcAuditMode, PqcAuditSummary, PqcFinding, PqcStatus};

    fn mode_count(mode: BreakUiMode, worst: usize, huge: usize) -> Option<usize> {
        match mode {
            BreakUiMode::Normal => None,
            BreakUiMode::Empty => Some(0),
            BreakUiMode::One => Some(1),
            BreakUiMode::WorstCase => Some(worst),
            BreakUiMode::Huge => Some(huge),
        }
    }

    pub(crate) fn apply_models_break_ui(
        mut live: Vec<LocalModelEntry>,
        mode: BreakUiMode,
    ) -> Vec<LocalModelEntry> {
        let Some(count) = mode_count(mode, 5, 1_024) else {
            return live;
        };
        if mode == BreakUiMode::One {
            return live.into_iter().take(1).collect();
        }
        if mode != BreakUiMode::Huge {
            live.clear();
        }
        live.extend((0..count).map(|i| {
            let cat = ModelCategoryTab::ALL[i % ModelCategoryTab::ALL.len()];
            let worst = mode == BreakUiMode::WorstCase;
            let (id, display_name, engine, summary, download_gb, min_ram, ctx, opt_in, tag) =
                match (worst, i) {
                    (true, 0) => (
                        "worst-nemotron-long".into(),
                        format!("NVIDIA Nemotron-3.5-Decision-8B ({WORST_LONG_NAME})"),
                        "vLLM / SGLang (NVFP4)",
                        format!("Stress row for {WORST_EMAIL}."),
                        250.4,
                        64,
                        131_072,
                        true,
                        Some("64 GB+ · Stress Test"),
                    ),
                    (true, 1) => (
                        "worst-short-name".into(),
                        BreakUiHarness::WORST_SHORT_NAME.into(),
                        "MLX",
                        format!("1-char name check · {WORST_ZWJ_EMOJI} · {WORST_VIETNAMESE}"),
                        0.4,
                        8,
                        4_096,
                        false,
                        None,
                    ),
                    (true, 2) => (
                        "worst-smarter-deepseek".into(),
                        format!("DeepSeek-V4.1-Flash-1214 ({WORST_LONG_NAME})"),
                        "llama.cpp (Engram 5-shard)",
                        format!("64 GB+ 1-bit MoE for {WORST_EMAIL}."),
                        250.4,
                        64,
                        32_768,
                        true,
                        Some("64 GB+ · 1-bit MoE"),
                    ),
                    (true, 3) => (
                        "worst-scientific-bioemu".into(),
                        format!("BioEmu2-MLX Ensemble ({WORST_LONG_NAME})"),
                        "MLX + Metal",
                        format!("{WORST_SUFFIX_NAME} · {WORST_MARKUP} · {WORST_MULTILINE}"),
                        2.0,
                        16,
                        0,
                        false,
                        Some("Recommended for Science"),
                    ),
                    (true, _) => (
                        "worst-abliterated-deepseek".into(),
                        format!("DeepSeek-V4.1-Flash-1214 Abliterated ({WORST_LONG_NAME})"),
                        "MLX",
                        format!("Opt-in research model · {WORST_MULTILINE}"),
                        250.4,
                        512,
                        32_768,
                        true,
                        None,
                    ),
                    (false, _) => (
                        format!("break-model-{i:04}"),
                        format!("Catalog Stress Model #{:04} ({})", i + 1, cat.label()),
                        "llama.cpp",
                        format!("Stress row for {WORST_EMAIL}."),
                        8.5,
                        16,
                        32_768,
                        false,
                        None,
                    ),
                };
            let is_external = uses_external_decision_runtime(&id, engine, None);
            LocalModelEntry {
                id,
                display_name,
                category: cat,
                engine: engine.into(),
                repo: if worst && i != 1 {
                    WORST_REPO_ID.into()
                } else {
                    format!("org-{i:04}/model-gguf")
                },
                revision: format!("{i:040x}"),
                download_url: BreakUiHarness::WORST_URL.into(),
                license: "Apache-2.0".into(),
                summary,
                evidence: String::new(),
                download_gb,
                working_memory_gb: download_gb + 1.7,
                min_ram_gib: min_ram,
                context_tokens: ctx,
                installed: (worst && i == 1) || (!worst && i % 11 == 0),
                has_partials: worst && (i == 0 || i == 2),
                partial_bytes: if worst && (i == 0 || i == 2) {
                    42_000_000
                } else {
                    0
                },
                pinned_catalog_id: None,
                pinned_files: Vec::new(),
                opt_in_large: opt_in,
                supports_vision: i % 3 == 0,
                supports_tools: ctx > 0,
                is_external_decision: is_external,
                chat_runnable: cat.chat_runnable(ctx, is_external),
                supports_unfiltered_lora: false,
                recommended_for_host: i == 0 || (worst && i == 1),
                highlight_tag: tag.map(str::to_owned),
            }
        }));
        live
    }

    pub(crate) fn swarm_rows_for_mode(mode: BreakUiMode) -> Vec<SwarmCatalogRow> {
        let Some(count) = mode_count(mode, 2, 1_284) else {
            return Vec::new();
        };
        (0..count)
            .map(|i| SwarmCatalogRow {
                id: format!("of-break-{i:04}"),
                repo_id: if mode == BreakUiMode::WorstCase && i == 0 {
                    WORST_REPO_ID.into()
                } else {
                    format!("openface-community/pack-{i:04}-gguf")
                },
                revision: format!("{i:012x}"),
                size_label: format!("{:.1} GB", 2.4 + (i % 40) as f64 * 0.7),
                seeders: ((i * 17) % 500) as u32 + 1,
                witness_verified: i % 19 != 0,
                health_label: Format::pick(i % 7 == 0, "Limited peers", "Available").into(),
                source_url: BreakUiHarness::WORST_URL.into(),
            })
            .collect()
    }

    pub(crate) fn rag_hits_for_mode(mode: BreakUiMode) -> Vec<RagHitRow> {
        let Some(count) = mode_count(mode, 2, 1_284) else {
            return Vec::new();
        };
        (0..count)
            .map(|i| RagHitRow {
                id: format!("rag-break-{i:04}"),
                rel_path: if mode == BreakUiMode::WorstCase && i == 0 {
                    format!("archive/{WORST_LONG_NAME}/report.md")
                } else {
                    format!("knowledge/document-{i:04}.md")
                },
                citation: format!("document-{i:04}.md:L1-L12"),
                snippet: format!("Indexed local excerpt #{}: {WORST_EMAIL}.", i + 1),
                tags: "#local #preview".into(),
            })
            .collect()
    }

    pub(crate) fn benchmark_receipts_for_mode(
        live: &[BenchmarkReceiptRow],
        mode: BreakUiMode,
    ) -> Vec<BenchmarkReceiptRow> {
        let Some(count) = mode_count(mode, 1, 1_284) else {
            return live.to_vec();
        };
        if mode == BreakUiMode::One && !live.is_empty() {
            return live[..1].to_vec();
        }
        (0..count)
            .map(|i| BenchmarkReceiptRow {
                id: format!("rcpt-break-{i:04}"),
                model_name: if mode == BreakUiMode::WorstCase {
                    WORST_REPO_ID.into()
                } else {
                    format!("Local Benchmark Model #{:04}", i + 1)
                },
                suite: Format::pick(i % 2 == 0, "speed-mem-v1", "tool-call-v1").into(),
                headline: format!(
                    "{:.1} tok/s · TTFT {} ms",
                    42.0 + (i % 120) as f64,
                    90 + (i % 300)
                ),
                sha256_short: format!("sha256:{i:012x}"),
                submitted: i % 13 == 0,
                verified_signature: true,
                evidence_tier: "cloak_signed".into(),
                signer_key_short: Some(format!("ed25519:{i:08x}")),
                permalink: None,
                is_live: false,
            })
            .collect()
    }

    pub(crate) fn inbox_items_for_mode(
        live: &[LocalInboxEntry],
        mode: BreakUiMode,
    ) -> Vec<LocalInboxEntry> {
        let Some(count) = mode_count(mode, 2, 1_284) else {
            return live.to_vec();
        };
        if mode == BreakUiMode::One && !live.is_empty() {
            return live[..1].to_vec();
        }
        (0..count)
            .map(|i| LocalInboxEntry {
                id: format!("inb-break-{i:04}"),
                title: if mode == BreakUiMode::WorstCase && i == 0 {
                    WORST_LONG_NAME.into()
                } else {
                    format!("Captured Local Note #{:04}", i + 1)
                },
                preview: format!("Preview note for {WORST_EMAIL}."),
                content: format!("Captured Local Note #{:04} body.", i + 1),
                source_label: Format::pick(i % 3 == 0, "voice_transcript", "note").into(),
                status: Format::pick(i % 4 == 0, "Triaged", "Inbox"),
                created_at: "2026-12-16 UTC".into(),
                promoted: i % 4 == 0,
                promoted_to: Vec::new(),
                is_live: false,
            })
            .collect()
    }

    pub(crate) fn snapshots_for_mode(live: &[SnapshotRow], mode: BreakUiMode) -> Vec<SnapshotRow> {
        let Some(count) = mode_count(mode, 1, 1_024) else {
            return live.to_vec();
        };
        if mode == BreakUiMode::One && !live.is_empty() {
            return live[..1].to_vec();
        }
        (0..count)
            .map(|i| SnapshotRow {
                id: format!("snap-break-{i:04}"),
                kind: Format::pick(i % 2 == 0, "Profile", "Combined"),
                label: if mode == BreakUiMode::WorstCase {
                    format!("Checkpoint · {WORST_LONG_NAME}")
                } else {
                    format!("Knowledge Snapshot #{:04}", i + 1)
                },
                sha256_short: format!("{i:016x}"),
                created_at: "2026-12-16 UTC".into(),
                bytes: 4_096 + (i as u64 * 512),
            })
            .collect()
    }

    pub(crate) fn media_items_for_mode(mode: BreakUiMode) -> Vec<MediaItemRow> {
        let Some(count) = mode_count(mode, 1, 1_284) else {
            return Vec::new();
        };
        (0..count)
            .map(|i| MediaItemRow {
                id: format!("med-break-{i:04}"),
                filename: if mode == BreakUiMode::WorstCase {
                    format!("IMG_{WORST_LONG_NAME}.heic")
                } else {
                    format!("local-capture-{i:04}.png")
                },
                kind: Format::pick(i % 2 == 0, "Image · OCR", "Audio · Transcript"),
                summary: format!("On-device indexed media #{}.", i + 1),
                size_bytes: 512_000 + (i as u64 * 4_096),
            })
            .collect()
    }

    pub(crate) fn pqc_report_for_mode(
        live: Option<PqcAuditReport>,
        mode: BreakUiMode,
    ) -> Option<PqcAuditReport> {
        let Some(count) = mode_count(mode, 1, 1_024) else {
            return live;
        };
        if count == 0 {
            return None;
        }
        let findings: Vec<PqcFinding> = (0..count)
            .map(|i| PqcFinding {
                id: format!("pqc-preview-{i:04}"),
                technology: "openssh".into(),
                title: if mode == BreakUiMode::WorstCase {
                    format!("OpenSSH · {WORST_LONG_NAME}")
                } else {
                    format!("OpenSSH host #{:04}", i + 1)
                },
                source: "machine".into(),
                evidence: "SSH key exchange order".into(),
                status: match i % 3 {
                    0 => PqcStatus::UpgradeRecommended,
                    1 => PqcStatus::ManualCheck,
                    _ => PqcStatus::QuantumReady,
                },
                urgency: "prepare_soon".into(),
                owner: "you".into(),
                summary: "Review key exchange algorithm.".into(),
                verify_command: "ssh -G example.com | grep -i '^kexalgorithms'".into(),
                cookbook_id: "openssh".into(),
            })
            .collect();
        let mut summary = PqcAuditSummary::default();
        for f in &findings {
            match f.status {
                PqcStatus::UpgradeRecommended => summary.upgrade_recommended += 1,
                PqcStatus::ManualCheck => summary.manual_check += 1,
                PqcStatus::QuantumReady => summary.quantum_ready += 1,
            }
        }
        Some(PqcAuditReport {
            schema_version: cloak_core::pqc_audit::PQC_AUDIT_SCHEMA_VERSION.into(),
            mode: PqcAuditMode::OfflineMachine,
            offline_only: true,
            target_label: "This Device".into(),
            scanned_at: "2026-12-16T09:59:59Z".into(),
            platform: std::env::consts::OS.into(),
            summary,
            findings,
            not_in_use: Vec::new(),
            notes: Vec::new(),
        })
    }

    pub(crate) fn websites_for_mode(
        live: &[(String, String, String)],
        mode: BreakUiMode,
    ) -> Vec<(String, String, String)> {
        let Some(count) = mode_count(mode, 2, 1_024) else {
            return live.to_vec();
        };
        if mode == BreakUiMode::One && !live.is_empty() {
            return live[..1].to_vec();
        }
        (0..count)
            .map(|i| {
                (
                    if mode == BreakUiMode::WorstCase && i == 0 {
                        BreakUiHarness::WORST_URL.into()
                    } else {
                        format!("https://docs.example.org/guide-{i:04}/")
                    },
                    format!("Offline Docs #{:04}", i + 1),
                    format!("Saved · {}", Format::plural((i % 60) + 1, "page", "pages")),
                )
            })
            .collect()
    }

    pub(crate) fn apply_packs_break_ui(
        live: Vec<CategorizedOfflinePack>,
        mode: BreakUiMode,
    ) -> Vec<CategorizedOfflinePack> {
        let Some(count) = mode_count(mode, OfflinePackGroup::ALL.len(), 1_284) else {
            return live;
        };
        if mode == BreakUiMode::One {
            return live.into_iter().take(1).collect();
        }
        (0..count)
            .map(|i| {
                let group = OfflinePackGroup::ALL[i % 3];
                CategorizedOfflinePack {
                    id: format!("break-pack-{i:04}"),
                    group,
                    name: if mode == BreakUiMode::WorstCase && i == 0 {
                        format!("Offline Pack · {WORST_LONG_NAME}")
                    } else {
                        format!("Offline Pack #{:04} ({})", i + 1, group.title())
                    },
                    summary: "Virtualized offline pack stress row.".into(),
                    source_url: BreakUiHarness::WORST_URL.into(),
                    installed_files: usize::from(i % 7 == 0),
                    total_files: 3,
                    size_label: format!("{} MB", 24 + (i % 400)),
                    requires_tor: group == OfflinePackGroup::PrivateMoneyTor,
                    searchable: group == OfflinePackGroup::LocalAi,
                }
            })
            .collect()
    }
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
pub(crate) use fixtures::{
    apply_models_break_ui, apply_packs_break_ui, benchmark_receipts_for_mode, inbox_items_for_mode,
    media_items_for_mode, pqc_report_for_mode, rag_hits_for_mode, snapshots_for_mode,
    swarm_rows_for_mode, websites_for_mode,
};
