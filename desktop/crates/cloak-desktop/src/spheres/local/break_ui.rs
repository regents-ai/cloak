//! Dev-only `/break-ui` stress datasets across all 7 Local pillars (data-boundary injection only).

use crate::runtime_packs::RuntimePackGroup;
use crate::spheres::local::catalog::{
    CategorizedOfflinePack, LocalModelEntry, ModelCategoryTab, uses_external_decision_runtime,
};
use cloak_core::pqc_audit::{PqcAuditMode, PqcAuditReport, PqcAuditSummary, PqcFinding, PqcStatus};
pub(crate) use cloak_ui_kit::WORST_NAME as WORST_LONG_NAME;
use cloak_ui_kit::{
    BreakUiMode, WORST_EMAIL, WORST_MARKUP, WORST_MULTILINE, WORST_SHORT_NAME, WORST_SUFFIX_NAME,
    WORST_URL, WORST_VIETNAMESE, WORST_ZWJ_EMOJI, pick, pipe_parse,
};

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

fn mk_model(
    id: String,
    display_name: String,
    category: ModelCategoryTab,
    meta: (&str, &str, &str, &str, &str, String),
    specs: (f64, f64, u32, u32),
    flags: (bool, bool, u64, bool, bool, bool, bool),
    highlight_tag: Option<&str>,
) -> LocalModelEntry {
    let is_external_decision = uses_external_decision_runtime(&id, meta.0, None);
    LocalModelEntry {
        id,
        display_name,
        category,
        engine: meta.0.into(),
        repo: meta.1.into(),
        revision: meta.2.into(),
        download_url: meta.3.into(),
        license: meta.4.into(),
        summary: meta.5,
        evidence: String::new(),
        download_gb: specs.0,
        working_memory_gb: specs.1,
        min_ram_gib: specs.2,
        context_tokens: specs.3,
        installed: flags.0,
        has_partials: flags.1,
        partial_bytes: flags.2,
        pinned_catalog_id: None,
        opt_in_large: flags.3,
        supports_vision: flags.4,
        supports_tools: flags.5,
        is_external_decision,
        chat_runnable: category.chat_runnable(specs.3, is_external_decision),
        supports_unfiltered_lora: false,
        recommended_for_host: flags.6,
        highlight_tag: highlight_tag.map(str::to_owned),
    }
}

pub(crate) fn apply_models_break_ui(
    live: Vec<LocalModelEntry>,
    mode: BreakUiMode,
) -> Vec<LocalModelEntry> {
    use ModelCategoryTab as C;
    match mode {
        BreakUiMode::Normal => live,
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => live.into_iter().take(1).collect(),
        BreakUiMode::WorstCase => [
            (
                "worst-nemotron-long",
                format!("NVIDIA Nemotron-3.5-Decision-8B ({WORST_LONG_NAME})"),
                C::FastDecisions,
                (
                    "vLLM / SGLang (NVFP4)",
                    WORST_REPO_ID,
                    "9f8e7d6c5b4a",
                    WORST_URL,
                    "NVIDIA Open",
                    format!("Stress row for {WORST_EMAIL}."),
                ),
                (250.4, 64.0, 64, 131_072),
                (false, true, 42_000_000, true, true, true, false),
                Some("64 GB+ · Stress Test"),
            ),
            (
                "worst-short-name",
                WORST_SHORT_NAME.into(),
                C::EverydayAgentic,
                (
                    "MLX",
                    "a/b",
                    "main",
                    "https://huggingface.co/a/b/tree/main",
                    "MIT",
                    format!("1-char name check · {WORST_ZWJ_EMOJI} · {WORST_VIETNAMESE}"),
                ),
                (0.4, 1.0, 8, 4_096),
                (true, false, 0, false, false, false, true),
                None,
            ),
            (
                "worst-smarter-deepseek",
                format!("DeepSeek-V4.1-Flash-1214 ({WORST_LONG_NAME})"),
                C::SmarterSlower,
                (
                    "llama.cpp (Engram 5-shard)",
                    WORST_REPO_ID,
                    "d84dcdef7b15",
                    WORST_URL,
                    "MIT",
                    format!("64 GB+ 1-bit MoE for {WORST_EMAIL}."),
                ),
                (250.4, 48.0, 64, 32_768),
                (false, true, 42_000_000, true, false, true, false),
                Some("64 GB+ · 1-bit MoE"),
            ),
            (
                "worst-scientific-bioemu",
                format!("BioEmu2-MLX Ensemble ({WORST_LONG_NAME})"),
                C::Scientific,
                (
                    "MLX + Metal",
                    "bios-labs/BioEmu2-MLX",
                    "pending-pin-mlx",
                    WORST_URL,
                    "MIT",
                    format!("{WORST_SUFFIX_NAME} · {WORST_MARKUP} · {WORST_MULTILINE}"),
                ),
                (2.0, 10.7, 16, 0),
                (false, false, 0, false, false, false, false),
                Some("Recommended for Science"),
            ),
            (
                "worst-abliterated-deepseek",
                format!("DeepSeek-V4.1-Flash-1214 Abliterated ({WORST_LONG_NAME})"),
                C::UncensoredAbliterated,
                (
                    "MLX",
                    WORST_REPO_ID,
                    "d84dcdef7b15",
                    WORST_URL,
                    "MIT",
                    format!("Opt-in research model · {WORST_MULTILINE}"),
                ),
                (250.4, 256.0, 512, 32_768),
                (false, false, 0, true, false, true, false),
                None,
            ),
        ]
        .into_iter()
        .map(|(id, name, cat, meta, sp, fl, tag)| mk_model(id.into(), name, cat, meta, sp, fl, tag))
        .collect(),
        BreakUiMode::Huge => {
            let mut out = live;
            out.extend((0..1_024usize).map(|i| {
                let cat = C::ALL[i % C::ALL.len()];
                let repo = format!("org-{i:04}/model-checkpoint-gguf-q4");
                let rev = format!("{i:040x}");
                let url = format!("https://huggingface.co/{repo}/resolve/main/weights.gguf");
                mk_model(
                    format!("huge-model-{i:04}"),
                    format!("Catalog Stress Model #{:04} ({})", i + 1, cat.label()),
                    cat,
                    (
                        "llama.cpp",
                        &repo,
                        &rev,
                        &url,
                        "Apache-2.0",
                        "Virtualized catalog stress row.".into(),
                    ),
                    (8.5, 10.2, 16, 32_768),
                    (i % 11 == 0, false, 0, false, i % 3 == 0, true, false),
                    None,
                )
            }));
            out
        }
    }
}

pub(crate) fn swarm_rows_for_mode(mode: BreakUiMode) -> Vec<SwarmCatalogRow> {
    const NORMAL: &[&str] = &[
        "of-nemotron|nvidia/Nemotron-3.5-Decision-8B-NVFP4|9f8e7d6c5b4a|5.1 GB|42|1|Available",
        "of-qwen4|Qwen/Qwen4-35B-A3B|c93e56b88723|31.8 GB|128|1|Available",
        "of-deepseek|unsloth/DeepSeek-V4.1-Flash-1214-GGUF|d84dcdef7b15|250.4 GB|19|1|Limited peers",
        "of-inkling|oracomputing/Inkling-2-Mini-Ora-GGUF|bb3f8842fbaa|9.1 GB|64|1|Available",
    ];
    let parse = |rows: &[&str]| {
        pipe_parse(rows, 7, |p| SwarmCatalogRow {
            id: p[0].into(),
            repo_id: p[1].into(),
            revision: p[2].into(),
            size_label: p[3].into(),
            seeders: p[4].parse().unwrap_or(0),
            witness_verified: p[5] == "1",
            health_label: p[6].into(),
            source_url: format!("https://huggingface.co/{}", p[1]),
        })
    };
    match mode {
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => parse(&[NORMAL[0]]),
        BreakUiMode::Normal => parse(NORMAL),
        BreakUiMode::WorstCase => vec![
            SwarmCatalogRow {
                id: "of-worst-1".into(),
                repo_id: WORST_REPO_ID.into(),
                revision: "9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f".into(),
                size_label: "250.4 GB".into(),
                seeders: 999_999,
                witness_verified: true,
                health_label: "Available".into(),
                source_url: WORST_URL.into(),
            },
            SwarmCatalogRow {
                id: "of-worst-2".into(),
                repo_id: format!("mirror/{WORST_LONG_NAME}"),
                revision: "unverified-unsigned".into(),
                size_label: "1.2 TB".into(),
                seeders: 0,
                witness_verified: false,
                health_label: "0 P2P peers · HTTPS WebSeed only".into(),
                source_url: "https://mirror.northwind-holdings.example.test/archive".into(),
            },
        ],
        BreakUiMode::Huge => (0..1_284usize)
            .map(|i| SwarmCatalogRow {
                id: format!("of-huge-{i:04}"),
                repo_id: format!("openface-community/verified-model-pack-{i:04}-gguf"),
                revision: format!("{i:012x}"),
                size_label: format!("{:.1} GB", 2.4 + (i % 40) as f64 * 0.7),
                seeders: ((i * 17) % 500) as u32 + 1,
                witness_verified: i % 19 != 0,
                health_label: pick(i % 7 == 0, "Limited peers", "Available").into(),
                source_url: format!("https://huggingface.co/openface-community/pack-{i:04}"),
            })
            .collect(),
    }
}

pub(crate) fn rag_hits_for_mode(mode: BreakUiMode) -> Vec<RagHitRow> {
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![RagHitRow {
            id: "rag-n1".into(),
            rel_path: "juniper-pottery/workshop.md".into(),
            citation: "workshop.md:L1-L12".into(),
            snippet: "Updated workshop time: Saturday at 2 pm.".into(),
            tags: "#events #schedule".into(),
        }],
        BreakUiMode::WorstCase => vec![
            RagHitRow {
                id: "rag-w1".into(),
                rel_path: format!("archive/2026/{WORST_LONG_NAME}/Q3-final-report.md"),
                citation: "Q3-final-report.md:L1024-L1089".into(),
                snippet: format!("Contact {WORST_EMAIL} for {WORST_URL}."),
                tags: "#long-tag-without-spaces-for-overflow-verification".into(),
            },
            RagHitRow {
                id: "rag-w2".into(),
                rel_path: "a.md".into(),
                citation: "a.md:L1".into(),
                snippet: "Short single-line note.".into(),
                tags: String::new(),
            },
        ],
        BreakUiMode::Huge => (0..1_284usize)
            .map(|i| RagHitRow {
                id: format!("rag-huge-{i:04}"),
                rel_path: format!("knowledge/batch-{:02}/document-{i:04}.md", i % 24),
                citation: format!("document-{i:04}.md:L{}-L{}", (i % 90) + 1, (i % 90) + 18),
                snippet: format!(
                    "Indexed local excerpt #{}: cited from approved folder.",
                    i + 1
                ),
                tags: format!("#batch-{} #local", i % 24),
            })
            .collect(),
    }
}

fn one_or_sample<Row: Clone>(live: &[Row], sample: impl FnOnce() -> Row) -> Vec<Row> {
    vec![live.first().cloned().unwrap_or_else(sample)]
}

pub(crate) fn benchmark_receipts_for_mode(
    live: &[BenchmarkReceiptRow],
    mode: BreakUiMode,
) -> Vec<BenchmarkReceiptRow> {
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => one_or_sample(live, || BenchmarkReceiptRow {
            id: "rcpt-nemotron".into(),
            model_name: "NVIDIA Nemotron-3.5-Decision-8B".into(),
            suite: "tool-call-v1 (12/12)".into(),
            headline: "148.2 tok/s · TTFT 118 ms · 6.2 GB".into(),
            sha256_short: "sha256:8a4f2c91e0b3".into(),
            submitted: false,
            verified_signature: true,
            evidence_tier: "cloak_signed".into(),
            signer_key_short: Some("ed25519:3c81ab90".into()),
            permalink: None,
            is_live: false,
        }),
        BreakUiMode::WorstCase => vec![BenchmarkReceiptRow {
            id: "rcpt-worst".into(),
            model_name: WORST_REPO_ID.into(),
            suite: "tool-call-v1 · 12/12 strict JSON".into(),
            headline: "1,284.5 tok/s · TTFT 9,999 ms · 128.4 GB peak".into(),
            sha256_short: "sha256:9f8e7d6c5b4a4c3d8e2f1a0b9c8d7e6f".into(),
            submitted: true,
            verified_signature: true,
            evidence_tier: "cloak_signed".into(),
            signer_key_short: Some("ed25519:9f8e7d6c5b4a".into()),
            permalink: Some("https://regents.sh/cloak/benchmarks/worst".into()),
            is_live: false,
        }],
        BreakUiMode::Huge => (0..1_284usize)
            .map(|i| BenchmarkReceiptRow {
                id: format!("rcpt-huge-{i:04}"),
                model_name: format!("Local Benchmark Model #{:04}", i + 1),
                suite: pick(i % 2 == 0, "speed-mem-v1", "tool-call-v1").into(),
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
            .collect(),
    }
}

pub(crate) fn inbox_items_for_mode(
    live: &[LocalInboxEntry],
    mode: BreakUiMode,
) -> Vec<LocalInboxEntry> {
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => one_or_sample(live, || LocalInboxEntry {
            id: "inb-preview-1".into(),
            title: "Juniper Pottery weekend workshop update".into(),
            preview: "Saturday wheel-throwing workshop moved from 10 am to 2 pm.".into(),
            content: "Saturday wheel-throwing workshop moved from 10 am to 2 pm.".into(),
            source_label: "note".into(),
            status: "Inbox",
            created_at: "Preview".into(),
            promoted: false,
            promoted_to: Vec::new(),
            is_live: false,
        }),
        BreakUiMode::WorstCase => vec![
            LocalInboxEntry {
                id: "inb-w1".into(),
                title: WORST_LONG_NAME.into(),
                preview: format!("Email from {WORST_EMAIL} referencing {WORST_URL}."),
                content: format!("Email from {WORST_EMAIL} referencing {WORST_URL}."),
                source_label: "voice_transcript · long-recording-2026-12-16.wav".into(),
                status: "Inbox",
                created_at: "2026-12-16 UTC".into(),
                promoted: false,
                promoted_to: Vec::new(),
                is_live: false,
            },
            LocalInboxEntry {
                id: "inb-w2".into(),
                title: "Q".into(),
                preview: "Single character title test.".into(),
                content: "Single character title test.".into(),
                source_label: "note".into(),
                status: "Triaged",
                created_at: "2026-12-16 UTC".into(),
                promoted: true,
                promoted_to: vec!["library:q.md".into()],
                is_live: false,
            },
        ],
        BreakUiMode::Huge => (0..1_284usize)
            .map(|i| LocalInboxEntry {
                id: format!("inb-huge-{i:04}"),
                title: format!("Captured Local Note #{:04}", i + 1),
                preview: "Triage locally or promote into an approved Library folder.".into(),
                content: format!("Captured Local Note #{:04} body.", i + 1),
                source_label: pick(i % 3 == 0, "voice_transcript", "note").into(),
                status: pick(i % 4 == 0, "Triaged", "Inbox"),
                created_at: "2026-12-16 UTC".into(),
                promoted: i % 4 == 0,
                promoted_to: Vec::new(),
                is_live: false,
            })
            .collect(),
    }
}

pub(crate) fn snapshots_for_mode(live: &[SnapshotRow], mode: BreakUiMode) -> Vec<SnapshotRow> {
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => one_or_sample(live, || SnapshotRow {
            id: "snap-preview-1".into(),
            kind: "Combined",
            label: "Sample workspace checkpoint".into(),
            sha256_short: "a1b2c3d4e5f60718".into(),
            created_at: "Preview".into(),
            bytes: 12_480,
        }),
        BreakUiMode::WorstCase => vec![SnapshotRow {
            id: "snap-worst".into(),
            kind: "Combined",
            label: format!("Pre-upgrade checkpoint for {WORST_LONG_NAME}"),
            sha256_short: "9f8e7d6c5b4a4c3d".into(),
            created_at: "2026-12-16 09:42 UTC".into(),
            bytes: 18_432_990,
        }],
        BreakUiMode::Huge => (0..1_024usize)
            .map(|i| SnapshotRow {
                id: format!("snap-huge-{i:04}"),
                kind: pick(i % 2 == 0, "Profile", "Combined"),
                label: format!("Versioned Knowledge Snapshot #{:04}", i + 1),
                sha256_short: format!("{i:016x}"),
                created_at: "2026-12-16 UTC".into(),
                bytes: 4_096 + (i as u64 * 512),
            })
            .collect(),
    }
}

pub(crate) fn media_items_for_mode(mode: BreakUiMode) -> Vec<MediaItemRow> {
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![MediaItemRow {
            id: "med-n1".into(),
            filename: "workshop-flyer.png".into(),
            kind: "Image · OCR",
            summary: "Detected: Saturday Workshop 2 pm".into(),
            size_bytes: 1_840_000,
        }],
        BreakUiMode::WorstCase => vec![MediaItemRow {
            id: "med-w1".into(),
            filename: format!("IMG_20261216_{WORST_LONG_NAME}_v12.heic"),
            kind: "Image · Vision",
            summary: format!("Local caption referencing {WORST_EMAIL} and {WORST_URL}."),
            size_bytes: 1_450_220_000,
        }],
        BreakUiMode::Huge => (0..1_284usize)
            .map(|index| MediaItemRow {
                id: format!("med-huge-{index:04}"),
                filename: format!("local-capture-{index:04}.png"),
                kind: pick(index % 2 == 0, "Image · OCR", "Audio · Transcript"),
                summary: format!(
                    "On-device indexed media entry #{} (zero cloud uploads).",
                    index + 1
                ),
                size_bytes: 512_000 + (index as u64 * 4_096),
            })
            .collect(),
    }
}

pub(crate) fn pqc_report_for_mode(
    live: Option<PqcAuditReport>,
    mode: BreakUiMode,
) -> Option<PqcAuditReport> {
    let sample = |i: usize| PqcFinding {
        id: format!("pqc-preview-{i:04}"),
        technology: "openssh".into(),
        title: format!("OpenSSH host #{:04}", i + 1),
        source: "machine".into(),
        evidence: "SSH key exchange order".into(),
        status: match i % 3 {
            0 => PqcStatus::UpgradeRecommended,
            1 => PqcStatus::ManualCheck,
            _ => PqcStatus::QuantumReady,
        },
        urgency: "prepare_soon".into(),
        owner: "you".into(),
        summary: "Review the preferred key exchange algorithm.".into(),
        verify_command: "ssh -G example.com | grep -i '^kexalgorithms'".into(),
        cookbook_id: "openssh".into(),
    };
    let fixture = |findings| PqcAuditReport {
        schema_version: cloak_core::pqc_audit::PQC_AUDIT_SCHEMA_VERSION.into(),
        mode: PqcAuditMode::OfflineMachine,
        offline_only: true,
        target_label: "This Device".into(),
        scanned_at: "2026-12-16T09:59:59Z".into(),
        platform: std::env::consts::OS.into(),
        summary: PqcAuditSummary::default(),
        findings,
        not_in_use: Vec::new(),
        notes: Vec::new(),
    };
    let mut report = match mode {
        BreakUiMode::Normal => return live,
        BreakUiMode::Empty => return None,
        BreakUiMode::One => {
            let mut report = live
                .filter(|r| !r.findings.is_empty())
                .unwrap_or_else(|| fixture(vec![sample(0)]));
            report.findings.truncate(1);
            report
        }
        BreakUiMode::WorstCase => fixture(vec![PqcFinding {
            title: format!("OpenSSH · {WORST_LONG_NAME}"),
            evidence: format!("{WORST_EMAIL} prefers a classical key exchange"),
            ..sample(0)
        }]),
        BreakUiMode::Huge => fixture((0..1_024).map(sample).collect()),
    };
    let mut summary = PqcAuditSummary {
        files_scanned: report.summary.files_scanned,
        symlinks_skipped: report.summary.symlinks_skipped,
        not_in_use_count: report.not_in_use.len(),
        bytes_sent: 0,
        ..Default::default()
    };
    for finding in &report.findings {
        match finding.status {
            PqcStatus::UpgradeRecommended => summary.upgrade_recommended += 1,
            PqcStatus::ManualCheck => summary.manual_check += 1,
            PqcStatus::QuantumReady => summary.quantum_ready += 1,
        }
    }
    report.summary = summary;
    Some(report)
}

pub(crate) fn websites_for_mode(
    live: &[(String, String, String)],
    mode: BreakUiMode,
) -> Vec<(String, String, String)> {
    match mode {
        BreakUiMode::Normal => live.to_vec(),
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => one_or_sample(live, || {
            (
                "https://docs.python.org/3.12/".into(),
                "Python 3.12 Library Reference".into(),
                "Saved offline · 142 pages · searchable".into(),
            )
        }),
        BreakUiMode::WorstCase => vec![
            (
                WORST_URL.into(),
                format!("Offline Capture · {WORST_LONG_NAME}"),
                "Saved offline · 1,284 pages".into(),
            ),
            (
                "https://a.example/".into(),
                "A".into(),
                "Saved offline · 1 page".into(),
            ),
        ],
        BreakUiMode::Huge => (0..1_024usize)
            .map(|i| {
                (
                    format!("https://docs.example.org/guide-{i:04}/"),
                    format!("Offline Docs #{:04}", i + 1),
                    format!(
                        "Saved · {}",
                        cloak_ui_kit::human_plural((i % 60) + 1, "page", "pages")
                    ),
                )
            })
            .collect(),
    }
}

pub(crate) fn apply_packs_break_ui(
    live: Vec<CategorizedOfflinePack>,
    mode: BreakUiMode,
) -> Vec<CategorizedOfflinePack> {
    match mode {
        BreakUiMode::Normal => live,
        BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => live.into_iter().take(1).collect(),
        BreakUiMode::WorstCase => vec![
            CategorizedOfflinePack {
                id: "worst-pack-local".into(),
                group: RuntimePackGroup::LocalAi,
                name: format!("Offline Pack · {WORST_LONG_NAME}"),
                summary: format!("Stress pack for {WORST_EMAIL}."),
                source_url: WORST_URL.into(),
                installed_files: 1,
                total_files: 12,
                size_label: "48.6 GB".into(),
                requires_tor: false,
                searchable: true,
            },
            CategorizedOfflinePack {
                id: "worst-pack-tor".into(),
                group: RuntimePackGroup::PrivateMoney,
                name: "Private Money Prover Pack (Strict Tor)".into(),
                summary: "Tor-only proving bundle separate from Local AI.".into(),
                source_url: WORST_URL.into(),
                installed_files: 0,
                total_files: 3,
                size_label: "244 MB".into(),
                requires_tor: true,
                searchable: false,
            },
        ],
        BreakUiMode::Huge => (0..1_284usize)
            .map(|index| {
                let group = RuntimePackGroup::ALL[index % RuntimePackGroup::ALL.len()];
                CategorizedOfflinePack {
                    id: format!("huge-pack-{index:04}"),
                    group,
                    name: format!("Offline Pack #{:04} ({})", index + 1, group.title()),
                    summary: "Virtualized offline pack stress row.".into(),
                    source_url: format!(
                        "https://github.com/regents-ai/cloak/releases/tag/pack-{index:04}"
                    ),
                    installed_files: usize::from(index % 7 == 0),
                    total_files: 3,
                    size_label: format!("{} MB", 24 + (index % 400)),
                    requires_tor: group == RuntimePackGroup::PrivateMoney,
                    searchable: group == RuntimePackGroup::LocalAi,
                }
            })
            .collect(),
    }
}
