//! Pure Swarm / OpenFace / PirateFace / NostrFace formatting, inspection, and filtering helpers.

use crate::model_share::SwarmInspectResult;
use cloak_model_share::coordinator::CommittedInstallRecord;
use cloak_model_share::nostrface::NostrFaceCatalogResponse;
use cloak_model_share::openface::{OpenFaceAuditedItem, PACKING_VERSION_V1_1};
use cloak_model_share::pirateface::RemoteLookupStatus;
use cloak_model_share::runtime::{LiveTransferStatus, SeedingPolicyConfig};
use cloak_model_share::serverless::{VerifiedNostrFaceEvent, VerifiedServerlessPointer};
use cloak_model_share::storage_interop::{
    CrossSeedScanResult, HfCacheExportResult, OllamaExportResult, WeightDedupeReport,
};
use cloak_pack_sdk::path_safety::{
    end_truncate, format_bytes, format_thousands, middle_truncate, plural,
};

pub fn parse_include_patterns(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .take(16)
        .collect()
}

pub fn percent_u64(done: u64, total: u64) -> u64 {
    if total > 0 {
        (((done as u128) * 100) / (total as u128)).min(100) as u64
    } else {
        0
    }
}

pub fn download_progress(done: u64, total: u64) -> (u64, String) {
    (
        percent_u64(done, total),
        format!("{} / {}", format_bytes(done), format_bytes(total)),
    )
}

pub fn swarm_warnings(
    typo: Option<&str>,
    pickles: usize,
    python: bool,
    issue: Option<&str>,
) -> String {
    let mut warnings = String::new();
    if let Some(target) = typo {
        warnings.push_str(&format!(
            " · ⚠ Possible typosquat of {}",
            middle_truncate(target, 28)
        ));
    }
    if pickles > 0 {
        warnings.push_str(&format!(
            " · ⚠ Pickle warning ({})",
            plural(pickles, "file", "files")
        ));
    }
    if python {
        warnings.push_str(" · ⚠ Contains Python code");
    }
    if let Some(issue) = issue {
        warnings.push_str(&format!(" · ⚠ {issue}"));
    }
    warnings
}

pub fn nostrface_warnings(e: &VerifiedNostrFaceEvent) -> String {
    swarm_warnings(
        e.typosquat_of.as_deref(),
        e.pickle_warning_files.len(),
        e.has_python_code || !e.python_warning_files.is_empty(),
        None,
    )
}

pub fn nostrface_format_hint(e: &VerifiedNostrFaceEvent) -> &'static str {
    let mut mlx = e.repo_id.to_ascii_lowercase().contains("mlx");
    let mut safetensors = false;
    for file in &e.files {
        let path = file.path.to_ascii_lowercase();
        if path.ends_with(".gguf") {
            return "GGUF · Local Chat ready";
        }
        mlx |= path.contains("mlx");
        safetensors |= path.ends_with(".safetensors");
    }
    if mlx {
        "MLX · Local Chat ready"
    } else if safetensors {
        "BF16 Safetensors · Export HF / vLLM"
    } else {
        "Verified weights"
    }
}

pub fn format_swarm_catalog_row_meta(
    it: &OpenFaceAuditedItem,
    url: &str,
    warn_suffix: &str,
    narrow_320: bool,
) -> String {
    let witness_lbl = if it.locally_verified_witnesses > 0 {
        format!(
            "{} Ed25519 verified",
            plural(it.locally_verified_witnesses, "witness", "witnesses")
        )
    } else {
        "Unverified witness (P2P blocked)".into()
    };
    let mut extra = String::new();
    if it.packing_version == PACKING_VERSION_V1_1 {
        extra.push_str(" · Packing v1.1");
    }
    if it.auxiliary_gguf_filtered_count > 0 {
        let files = plural(
            it.auxiliary_gguf_filtered_count,
            "auxiliary GGUF",
            "auxiliary GGUFs",
        );
        extra.push_str(&format!(" · {files} filtered"));
    }
    format!(
        "rev {} · {} · {} · {}{extra} · {witness_lbl} · {}{warn_suffix}",
        middle_truncate(&it.revision, if narrow_320 { 8 } else { 14 }),
        format_bytes(it.total_size_bytes),
        plural(it.seeder_count as usize, "peer", "peers"),
        it.health,
        middle_truncate(url, if narrow_320 { 22 } else { 44 })
    )
}

pub fn format_serverless_summary(ptr: &VerifiedServerlessPointer) -> String {
    match ptr {
        VerifiedServerlessPointer::Bep44(b) => format!(
            "Verified BEP-44 DHT pointer · seq {} · rev {} · {} · v1 {} · v2 {} · {}",
            b.seq,
            middle_truncate(&b.revision, 12),
            format_bytes(b.size_bytes),
            middle_truncate(&b.infohash_v1, 14),
            middle_truncate(&b.infohash_v2, 14),
            if b.trusted_official_witness {
                "Official pinned witness"
            } else {
                "Unpinned key"
            },
        ),
        VerifiedServerlessPointer::NostrNip35(n) => format!(
            "Verified Nostr NIP-35 event · {} ({}) · rev {} · v2 {} · {}",
            middle_truncate(&n.repo_id, 44),
            n.repo_type,
            middle_truncate(&n.revision, 12),
            middle_truncate(&n.witness_pointer.infohash_v2, 14),
            if n.witness_pointer.trusted_official_witness {
                "Official pinned witness"
            } else {
                "Unpinned key"
            },
        ),
        VerifiedServerlessPointer::NostrFace(nf) => format!(
            "Verified NostrFace BIP-340 event · {} · rev {} · {} · v2 {} · {}",
            middle_truncate(&nf.repo_id, 44),
            middle_truncate(&nf.revision, 12),
            format_bytes(nf.total_size_bytes),
            middle_truncate(&nf.infohash_v2, 14),
            if nf.trusted_official_indexer {
                "Official NostrFace indexer"
            } else {
                "Unpinned indexer"
            },
        ),
    }
}

pub fn format_inspect_summary(insp: &SwarmInspectResult) -> String {
    let opt = |h: &Option<String>, n| {
        h.as_deref()
            .map_or_else(|| "none".into(), |s| middle_truncate(s, n))
    };
    match insp {
        SwarmInspectResult::Magnet(m) => format!(
            "Magnet · v1: {} · v2: {} · {} · {} tracker hint(s) · {}",
            middle_truncate(&m.infohash_v1, 20),
            opt(&m.infohash_v2, 20),
            if m.is_hybrid_v2 {
                "BEP-52 hybrid"
            } else {
                "v1 only"
            },
            m.tracker_hints.len(),
            m.display_name.as_deref().unwrap_or("unnamed"),
        ),
        SwarmInspectResult::Torrent(t) => format!(
            "Torrent '{}' · {} · {} · v1: {} · v2: {} · {} · {}",
            middle_truncate(&t.name, 40),
            plural(t.file_count, "file", "files"),
            t.total_bytes_decimal,
            middle_truncate(&t.infohash_v1, 16),
            opt(&t.infohash_v2, 16),
            if t.is_hybrid_v2 {
                "BEP-52 hybrid"
            } else {
                "v1"
            },
            if t.pickle_warning_files.is_empty() {
                "No pickle warnings"
            } else {
                "⚠ Pickle files detected"
            },
        ),
    }
}

pub fn format_live_transfer_detail(tr: &LiveTransferStatus) -> (u64, String) {
    let (total, kind, phase) = (tr.total_bytes, &tr.kind, &tr.phase);
    let pct = percent_u64(tr.downloaded_bytes, total);
    let peers = plural(tr.live_peers, "peer", "peers");
    let detail = if let Some(err) = &tr.error {
        format!("{kind} · {phase} · error: {}", end_truncate(err, 96))
    } else if kind == "seed" {
        format!(
            "seed · {phase} · uploaded {} · {}/s up · {peers}",
            format_bytes(tr.uploaded_bytes),
            format_bytes(tr.upload_speed_bps)
        )
    } else {
        let size = if total == 0 {
            "unknown size".into()
        } else {
            format!("{} ({pct}%)", format_bytes(total))
        };
        format!(
            "{kind} · {phase} · {} / {size} · {}/s · {peers}",
            format_bytes(tr.downloaded_bytes),
            format_bytes(tr.download_speed_bps)
        )
    };
    (pct, detail)
}

pub fn format_committed_install_sub(
    inst: &CommittedInstallRecord,
    seed_block: Option<&str>,
    name_limit: usize,
) -> String {
    format!(
        "{} · {} · {} · {}",
        format_bytes(inst.total_bytes),
        plural(inst.files.len(), "file", "files"),
        end_truncate(
            inst.license_spdx
                .as_deref()
                .unwrap_or("license unspecified"),
            name_limit
        ),
        seed_block.unwrap_or("Eligible for opt-in seeding (off by default)")
    )
}

pub fn format_seeding_policy_saved_notice(saved: &SeedingPolicyConfig) -> String {
    let preset =
        cloak_pack_sdk::path_safety::humanize_debug_enum(&format!("{:?}", saved.preset));
    format!(
        "Saved seeding policy ({preset} · {} KiB/s · {} budget · {}h TTL).",
        (saved.upload_cap_bps / 1024) as u32,
        format_bytes(saved.byte_budget),
        saved.ttl_hours
    )
}

pub fn format_seeding_policy_limits(cfg: &SeedingPolicyConfig) -> String {
    format!(
        "Upload Cap: {}/s · Budget: {} · TTL: {}h · Storage Cap: {}",
        format_bytes(cfg.upload_cap_bps),
        format_bytes(cfg.byte_budget),
        cfg.ttl_hours,
        format_bytes(cfg.storage_budget_bytes),
    )
}

pub fn format_packed_install_notice(inst: &CommittedInstallRecord) -> String {
    format!(
        "Packed {} ({} · {}) under Packing Standard v1.1 — ready in Committed Bundles.",
        inst.repo_id.as_deref().unwrap_or(&inst.install_id),
        format_bytes(inst.total_bytes),
        plural(inst.files.len(), "file", "files"),
    )
}

pub fn format_packed_install_summary(inst: &CommittedInstallRecord) -> String {
    format!(
        "Last packed: {} · {} · {} · install {}",
        inst.repo_id.as_deref().unwrap_or(&inst.install_id),
        format_bytes(inst.total_bytes),
        plural(inst.files.len(), "file", "files"),
        middle_truncate(&inst.install_id, 24),
    )
}

pub fn format_dedupe_notice(r: &WeightDedupeReport, apply_cow: bool) -> String {
    if apply_cow {
        format!(
            "CoW dedupe finished: {} file(s) deduplicated, {} reclaimed.",
            r.files_deduped,
            format_bytes(r.reclaimed_bytes)
        )
    } else {
        format!(
            "Dedupe dry-run scanned {} file(s): {} duplicate(s), {} reclaimable.",
            format_thousands(r.files_scanned as u64),
            format_thousands(r.duplicate_files as u64),
            format_bytes(r.reclaimable_bytes)
        )
    }
}

pub fn format_dedupe_card(d: &WeightDedupeReport) -> (String, String) {
    (
        format!(
            "Weight Cache Dedupe · {} scanned · {} duplicate(s)",
            format_thousands(d.files_scanned as u64),
            format_thousands(d.duplicate_files as u64)
        ),
        format!(
            "Reclaimable: {} · Reclaimed: {} · {}",
            format_bytes(d.reclaimable_bytes),
            format_bytes(d.reclaimed_bytes),
            d.note
        ),
    )
}

pub fn format_cross_seed_notice(r: &CrossSeedScanResult) -> String {
    format!(
        "Cross-seed scan visited {} file(s): {} repo match(es) ({} full).",
        format_thousands(r.stats.files_visited as u64),
        format_thousands(r.stats.matched_repos as u64),
        format_thousands(r.stats.full_repos as u64),
    )
}

pub fn format_cross_seed_card(cs: &CrossSeedScanResult) -> (String, String) {
    (
        format!(
            "Local Cross-Seed Scan · {} repo match(es) · {} full",
            format_thousands(cs.stats.matched_repos as u64),
            format_thousands(cs.stats.full_repos as u64)
        ),
        format!(
            "Visited {} file(s) across {} cache dir(s); {} matched.",
            format_thousands(cs.stats.files_visited as u64),
            cs.scanned_dirs.len(),
            format_bytes(cs.stats.matched_bytes)
        ),
    )
}

pub fn format_hf_export_notice(r: &HfCacheExportResult) -> String {
    format!(
        "Exported {} to Hugging Face cache ({}, {} CoW clones).",
        r.repo_id,
        format_bytes(r.total_bytes),
        r.cow_clones
    )
}

pub fn format_hf_export_card(hf: &HfCacheExportResult, name_limit: usize) -> (String, String) {
    (
        format!(
            "Exported to Hugging Face Cache · {}",
            middle_truncate(&hf.repo_id, name_limit)
        ),
        format!(
            "{} ({}) · {} CoW clone(s), {} atomic copy(ies) · {}",
            plural(hf.files_written, "file", "files"),
            format_bytes(hf.total_bytes),
            hf.cow_clones,
            hf.atomic_copies,
            middle_truncate(&hf.repo_cache_dir, name_limit)
        ),
    )
}

pub fn format_ollama_export_card(ol: &OllamaExportResult, name_limit: usize) -> (String, String) {
    (
        format!(
            "Prepared Ollama Modelfile · {}",
            middle_truncate(&ol.model_name, name_limit)
        ),
        format!(
            "Isolated GGUF + owner-only Modelfile ready: {}",
            middle_truncate(&ol.command_hint, name_limit)
        ),
    )
}

pub fn format_sha256_empty_note(status: RemoteLookupStatus) -> String {
    let note = match status {
        RemoteLookupStatus::Skipped => "Local snapshot only (PirateFace skipped).",
        RemoteLookupStatus::Ok => "Checked local snapshot and PirateFace.",
        RemoteLookupStatus::PolicyDenied => "PirateFace query blocked by active security profile.",
        RemoteLookupStatus::Unavailable => "PirateFace lookup unavailable.",
    };
    format!("No provenance matches found. {note}")
}

pub fn format_nostrface_section_note(nf: &NostrFaceCatalogResponse, name_limit: usize) -> String {
    let src = if nf.not_modified {
        "Cache up to date"
    } else if nf.from_cache {
        "Offline cache"
    } else {
        "Live catalog"
    };
    format!(
        "{src} · {} · {} · {}",
        if nf.via_tor { "Tor" } else { "Direct" },
        middle_truncate(&nf.api_base, name_limit),
        end_truncate(&nf.note, 120)
    )
}

pub fn format_p2p_confirm_body(include_patterns: &[String], allow_dht: bool) -> String {
    let filter_note = if include_patterns.is_empty() {
        "Full archive".to_owned()
    } else {
        format!("Selective quant filter: {}", include_patterns.join(", "))
    };
    let dht_note = if allow_dht {
        "Mainline DHT: ON (opt-in)"
    } else {
        "Mainline DHT: OFF"
    };
    format!(
        "Confined P2P downloads run with uploads disabled inside OS confinement, but \
         still expose your IP address to public trackers and peers. Seeding remains OFF \
         unless separately enabled. ({filter_note} · {dht_note}.)"
    )
}

pub fn swarm_transport_description(online_ok: bool, posture_p2p_allowed: bool) -> &'static str {
    if !online_ok {
        "Local only, Anonymous cloud and Offline session block HTTPS and P2P transfers."
    } else if posture_p2p_allowed {
        "8x HTTPS is the default. Confined P2P requires consent to share your IP address."
    } else {
        "8x HTTPS is available. Confined P2P requires OS worker confinement."
    }
}

pub fn swarm_mirror_description(via_tor_eff: bool, tor_proxy_ready: bool) -> &'static str {
    if via_tor_eff && !tor_proxy_ready {
        "Tor proxy is offline. Start Cloak's Tor service before using Tor or .onion mirrors (BitTorrent P2P never routes over Tor)."
    } else if via_tor_eff {
        "Catalog sync, Nostr relays, and mirror browsing route through Cloak's Tor SOCKS5 proxy. BitTorrent P2P stays off Tor."
    } else {
        "Select openface.co, EU Tor (.onion), or a custom HTTPS mirror for catalog and snapshot requests."
    }
}
