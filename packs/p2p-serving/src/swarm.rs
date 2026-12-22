//! Pure Swarm / OpenFace / PirateFace / NostrFace formatting, inspection, and filtering helpers.

use cloak_model_share::openface::{OpenFaceAuditedItem, PACKING_VERSION_V1_1};
use cloak_model_share::serverless::{VerifiedNostrFaceEvent, VerifiedServerlessPointer};
use cloak_pack_sdk::path_safety::{format_bytes, middle_truncate, plural};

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
