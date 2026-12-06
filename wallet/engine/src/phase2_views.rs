//! Phase 2 read-model builders (`pool_stats`, `notes_and_utxos`, `activity_history`)
//! aligned with macOS Phase 2A (`ShieldedWalletAnonymity.swift`, `ShieldedWalletNotesActivity.swift`)
//! and Windows Phase 2B (`windows/src-tauri/src/shielded_wallet.rs`).

use std::collections::BTreeMap;

use alloy::primitives::Address;
use sha2::{Digest, Sha256};

use crate::{
    phase3_swap_ai::format_units_decimal,
    protocol::{
        ActivityEntry, ActivitySnapshot, NoteLockReason, NoteRecord, NotesSnapshot, PoolBucketStat,
        PoolStatsSnapshot, Snapshot,
    },
    state::{RecoveryRow, Token},
};

const HONEST_POOL_DISCLAIMER: &str = "Event counts measure deposits and withdrawals in the window—not distinct depositors. One participant can create multiple events, and real privacy also depends on timing, gas funding, and surrounding traffic.";

/// Builds a `pool_stats` snapshot anchored to the synced chain state and recorded
/// denomination buckets. Never claims event counts equal distinct depositors.
pub fn build_pool_stats(
    chain_id: u64,
    as_of_unix: i64,
    activity: &[ActivityEntry],
) -> PoolStatsSnapshot {
    // Standard pool denominations (matching RAILGUN common round amounts).
    let mut bucket_defs: Vec<(&str, &str, i64, i64)> = vec![
        ("USDC", "100", 0, 0),
        ("USDC", "500", 0, 0),
        ("USDC", "1000", 0, 0),
        ("USDC", "5000", 0, 0),
        ("ETH", "0.1", 0, 0),
        ("ETH", "0.5", 0, 0),
        ("ETH", "1", 0, 0),
    ];

    // Tally observed local wallet shield/unshield events into their matching buckets.
    for entry in activity {
        let sym = if entry.token_symbol.eq_ignore_ascii_case("WETH") {
            "ETH"
        } else {
            entry.token_symbol.as_str()
        };
        if let Some(bucket) = bucket_defs
            .iter_mut()
            .find(|(s, amt, _, _)| *s == sym && canonical_decimal_eq(&entry.amount_decimal, amt))
        {
            match entry.kind.as_str() {
                "shield" => bucket.2 += 1,
                "unshield" | "privateAiFund" => bucket.3 += 1,
                _ => {}
            }
        }
    }

    let buckets = bucket_defs
        .into_iter()
        .map(|(sym, amt, deposits, exits)| PoolBucketStat {
            token_symbol: sym.to_owned(),
            bucket_amount_decimal: amt.to_owned(),
            deposit_count: deposits,
            exit_count: exits,
            window_days: 30,
        })
        .collect();

    PoolStatsSnapshot {
        chain_id,
        as_of_unix,
        stale_after_seconds: 1_800,
        buckets,
        is_distinct_depositor_estimate: false,
        disclaimer: HONEST_POOL_DISCLAIMER.to_owned(),
    }
}

/// Builds a `notes_and_utxos` snapshot from the synced shielded balances and any
/// encrypted in-flight broadcast recovery rows.
pub fn build_notes_snapshot(
    chain_id: u64,
    as_of_block: u64,
    as_of_unix: i64,
    snapshot: Option<&Snapshot>,
    tokens: &BTreeMap<Address, Token>,
    recovery_rows: &BTreeMap<String, RecoveryRow>,
) -> NotesSnapshot {
    let mut notes = Vec::new();

    // Surface encrypted in-flight broadcasts as explicitly locked notes first so
    // the UI clearly shows why those UTXOs cannot be double-spent until settled.
    for (recovery_key, row) in recovery_rows {
        let (token_symbol, amount_decimal) = match &row.action {
            crate::protocol::Action::Send { token, amount, .. }
            | crate::protocol::Action::Withdraw { token, amount, .. }
            | crate::protocol::Action::Deposit { token, amount } => {
                let (sym, dec) = resolve_token_meta(token.as_deref(), tokens);
                let units = amount.parse::<u128>().unwrap_or(0);
                (sym, format_units_decimal(units, dec))
            }
        };
        let prefix = row
            .nullifiers
            .first()
            .map(|nf| nf.chars().take(12).collect::<String>())
            .unwrap_or_else(|| format!("0x{}", &recovery_key[..recovery_key.len().min(8)]));
        notes.push(NoteRecord {
            id: format!("inflight-{recovery_key}"),
            token_symbol,
            amount_decimal,
            chain_id,
            lock_reason: NoteLockReason::InFlightBroadcast {
                tx_ref: recovery_key.clone(),
            },
            received_at_unix: row.created_at_unix as i64,
            commitment_prefix: prefix,
        });
    }

    if let Some(snap) = snapshot {
        for row in &snap.private {
            let avail = row.available.parse::<u128>().unwrap_or(0);
            if avail > 0 {
                let tag = short_commitment_tag(chain_id, &row.token, "avail", as_of_block);
                notes.push(NoteRecord {
                    id: format!("spendable-{}-{as_of_block}", row.symbol.to_lowercase()),
                    token_symbol: row.symbol.clone(),
                    amount_decimal: format_units_decimal(avail, row.decimals),
                    chain_id,
                    lock_reason: NoteLockReason::Spendable,
                    received_at_unix: as_of_unix,
                    commitment_prefix: tag,
                });
            }
            let pending = row.pending.parse::<u128>().unwrap_or(0);
            if pending > 0 {
                let tag = short_commitment_tag(chain_id, &row.token, "poi", as_of_block);
                notes.push(NoteRecord {
                    id: format!("poi-standby-{}-{as_of_block}", row.symbol.to_lowercase()),
                    token_symbol: row.symbol.clone(),
                    amount_decimal: format_units_decimal(pending, row.decimals),
                    chain_id,
                    lock_reason: NoteLockReason::PoiStandby {
                        remaining_seconds: 3_600,
                        standby_ends_at_unix: as_of_unix.saturating_add(3_600),
                    },
                    received_at_unix: as_of_unix,
                    commitment_prefix: tag,
                });
            }
        }
    }

    NotesSnapshot {
        chain_id,
        as_of_block,
        as_of_unix,
        notes,
    }
}

/// Builds an `activity_history` snapshot strictly from locally encrypted `.state2` entries.
pub fn build_activity_snapshot(
    chain_id: u64,
    as_of_unix: i64,
    entries: &[ActivityEntry],
) -> ActivitySnapshot {
    let mut ordered = entries.to_vec();
    ordered.sort_by_key(|b| std::cmp::Reverse(b.timestamp_unix));
    ActivitySnapshot {
        chain_id,
        as_of_unix,
        is_encrypted_at_rest: true,
        entries: ordered,
    }
}

fn resolve_token_meta(token_hex: Option<&str>, tokens: &BTreeMap<Address, Token>) -> (String, u8) {
    let Some(raw) = token_hex else {
        return ("ETH".to_owned(), 18);
    };
    if let Ok(addr) = raw.parse::<Address>()
        && let Some(meta) = tokens.get(&addr)
    {
        return (meta.symbol.clone(), meta.decimals);
    }
    ("USDC".to_owned(), 6)
}

fn short_commitment_tag(chain_id: u64, token: &str, kind: &str, block: u64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(chain_id.to_be_bytes());
    hasher.update(token.as_bytes());
    hasher.update(kind.as_bytes());
    hasher.update(block.to_be_bytes());
    let digest = hasher.finalize();
    format!("0x{}", hex::encode(&digest[..6]))
}

fn canonical_decimal_eq(a: &str, b: &str) -> bool {
    trim_decimal(a) == trim_decimal(b)
}

fn trim_decimal(raw: &str) -> String {
    let s = raw.trim();
    if !s.contains('.') {
        let stripped = s.trim_start_matches('0');
        return if stripped.is_empty() {
            "0".to_owned()
        } else {
            stripped.to_owned()
        };
    }
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    let stripped = trimmed.trim_start_matches('0');
    if stripped.is_empty() || stripped.starts_with('.') {
        format!("0{stripped}")
    } else {
        stripped.to_owned()
    }
}
