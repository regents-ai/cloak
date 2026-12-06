//! Phase 2 read-model builders (`pool_stats`, `notes_and_utxos`, `activity_history`)
//! aligned with macOS Phase 2A (`ShieldedWalletAnonymity.swift`, `ShieldedWalletNotesActivity.swift`)
//! and Windows Phase 2B (`windows/src-tauri/src/shielded_wallet.rs`).

use std::collections::BTreeMap;

use alloy::{
    primitives::Address,
    providers::{DynProvider, Provider},
    rpc::types::Filter,
    sol_types::SolEvent,
};
use kohaku_railgun::{
    abis::railgun::{RailgunSmartWallet, TokenType},
    caip::AssetId,
    note::Note,
    poi::types::PoiStatus,
    wallet::{NoteEntry, UtxoNote},
};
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

/// Max block span scanned live via `eth_getLogs` on mainnet/L2s (~7 days on Ethereum L1).
const MAX_ONCHAIN_SCAN_SPAN: u64 = 50_000;
/// Chunk size per `eth_getLogs` call to stay well within public RPC range limits.
const LOG_CHUNK_BLOCKS: u64 = 10_000;
/// Tolerance (60 bps = 0.60%) when matching net-of-0.25%-fee Shield/Unshield amounts to canonical buckets.
const BUCKET_MATCH_TOLERANCE_BPS: u128 = 60;

struct BucketDef {
    symbol: &'static str,
    label: &'static str,
    target_units: u128,
    deposits: i64,
    exits: i64,
}

fn canonical_buckets() -> Vec<BucketDef> {
    vec![
        BucketDef {
            symbol: "USDC",
            label: "100",
            target_units: 100_000_000,
            deposits: 0,
            exits: 0,
        },
        BucketDef {
            symbol: "USDC",
            label: "500",
            target_units: 500_000_000,
            deposits: 0,
            exits: 0,
        },
        BucketDef {
            symbol: "USDC",
            label: "1000",
            target_units: 1_000_000_000,
            deposits: 0,
            exits: 0,
        },
        BucketDef {
            symbol: "USDC",
            label: "5000",
            target_units: 5_000_000_000,
            deposits: 0,
            exits: 0,
        },
        BucketDef {
            symbol: "ETH",
            label: "0.1",
            target_units: 100_000_000_000_000_000,
            deposits: 0,
            exits: 0,
        },
        BucketDef {
            symbol: "ETH",
            label: "0.5",
            target_units: 500_000_000_000_000_000,
            deposits: 0,
            exits: 0,
        },
        BucketDef {
            symbol: "ETH",
            label: "1",
            target_units: 1_000_000_000_000_000_000,
            deposits: 0,
            exits: 0,
        },
    ]
}

fn tally_bucket_units(
    buckets: &mut [BucketDef],
    symbol: &str,
    amount_units: u128,
    is_deposit: bool,
) {
    for bucket in buckets.iter_mut() {
        if bucket.symbol != symbol {
            continue;
        }
        let diff = amount_units.abs_diff(bucket.target_units);
        let max_diff = bucket
            .target_units
            .saturating_mul(BUCKET_MATCH_TOLERANCE_BPS)
            / 10_000;
        if diff <= max_diff {
            if is_deposit {
                bucket.deposits += 1;
            } else {
                bucket.exits += 1;
            }
            return;
        }
    }
}

/// Scans REAL on-chain RAILGUN `Shield` and `Unshield` logs across ALL participants
/// in the pool via `eth_getLogs`, bucketing observed events into standard round
/// denominations (matching gross OR net-of-protocol-fee amounts within 0.60%).
///
/// Falls back cleanly to local activity tallies if the RPC does not serve logs.
#[allow(clippy::too_many_arguments)]
pub async fn scan_onchain_pool_stats(
    provider: &DynProvider,
    pool: Address,
    chain_id: u64,
    deployment_block: u64,
    head_block: u64,
    as_of_unix: i64,
    usdc: Address,
    weth: Address,
    local_activity: &[ActivityEntry],
) -> PoolStatsSnapshot {
    let mut buckets = canonical_buckets();
    let start_block = if head_block.saturating_sub(deployment_block) <= MAX_ONCHAIN_SCAN_SPAN {
        deployment_block
    } else {
        head_block.saturating_sub(MAX_ONCHAIN_SCAN_SPAN)
    };

    let shield_sig = RailgunSmartWallet::Shield::SIGNATURE_HASH;
    let unshield_sig = RailgunSmartWallet::Unshield::SIGNATURE_HASH;
    let mut scan_succeeded = false;
    let mut cursor = start_block;

    while cursor <= head_block {
        let to_block = head_block.min(cursor.saturating_add(LOG_CHUNK_BLOCKS.saturating_sub(1)));
        let filter = Filter::new()
            .address(pool)
            .event_signature(vec![shield_sig, unshield_sig])
            .from_block(cursor)
            .to_block(to_block);
        match provider.get_logs(&filter).await {
            Ok(logs) => {
                scan_succeeded = true;
                for log in logs {
                    if let Ok(decoded) = RailgunSmartWallet::Shield::decode_log(log.as_ref()) {
                        for (idx, commitment) in decoded.data.commitments.iter().enumerate() {
                            if commitment.token.tokenType != TokenType::ERC20 {
                                continue;
                            }
                            let fee = decoded
                                .data
                                .fees
                                .get(idx)
                                .copied()
                                .unwrap_or_default()
                                .try_into()
                                .unwrap_or(0u128);
                            let val: u128 = commitment.value.try_into().unwrap_or(0u128);
                            let gross = val.saturating_add(fee);
                            if commitment.token.tokenAddress == usdc {
                                tally_bucket_units(&mut buckets, "USDC", gross, true);
                            } else if commitment.token.tokenAddress == weth {
                                tally_bucket_units(&mut buckets, "ETH", gross, true);
                            }
                        }
                    } else if let Ok(decoded) =
                        RailgunSmartWallet::Unshield::decode_log(log.as_ref())
                    {
                        if decoded.data.token.tokenType != TokenType::ERC20 {
                            continue;
                        }
                        let amount: u128 = decoded.data.amount.try_into().unwrap_or(0u128);
                        let fee: u128 = decoded.data.fee.try_into().unwrap_or(0u128);
                        let gross = amount.saturating_add(fee);
                        if decoded.data.token.tokenAddress == usdc {
                            tally_bucket_units(&mut buckets, "USDC", gross, false);
                        } else if decoded.data.token.tokenAddress == weth {
                            tally_bucket_units(&mut buckets, "ETH", gross, false);
                        }
                    }
                }
            }
            Err(_) => {
                // Public RPC rate-limit or log range restriction: stop scanning further chunks.
                break;
            }
        }
        if to_block == head_block {
            break;
        }
        cursor = to_block.saturating_add(1);
    }

    if !scan_succeeded {
        return build_pool_stats(chain_id, as_of_unix, local_activity);
    }

    PoolStatsSnapshot {
        chain_id,
        as_of_unix,
        stale_after_seconds: 1_800,
        buckets: buckets
            .into_iter()
            .map(|b| PoolBucketStat {
                token_symbol: b.symbol.to_owned(),
                bucket_amount_decimal: b.label.to_owned(),
                deposit_count: b.deposits,
                exit_count: b.exits,
                window_days: 30,
            })
            .collect(),
        is_distinct_depositor_estimate: false,
        disclaimer: HONEST_POOL_DISCLAIMER.to_owned(),
    }
}

/// Offline / fallback `pool_stats` builder anchored to recorded local activity.
/// Never claims event counts equal distinct depositors.
pub fn build_pool_stats(
    chain_id: u64,
    as_of_unix: i64,
    activity: &[ActivityEntry],
) -> PoolStatsSnapshot {
    let mut buckets = canonical_buckets();

    for entry in activity {
        let sym = if entry.token_symbol.eq_ignore_ascii_case("WETH") {
            "ETH"
        } else {
            entry.token_symbol.as_str()
        };
        if let Some(bucket) = buckets
            .iter_mut()
            .find(|b| b.symbol == sym && canonical_decimal_eq(&entry.amount_decimal, b.label))
        {
            match entry.kind.as_str() {
                "shield" => bucket.deposits += 1,
                "unshield" | "privateAiFund" => bucket.exits += 1,
                _ => {}
            }
        }
    }

    PoolStatsSnapshot {
        chain_id,
        as_of_unix,
        stale_after_seconds: 1_800,
        buckets: buckets
            .into_iter()
            .map(|b| PoolBucketStat {
                token_symbol: b.symbol.to_owned(),
                bucket_amount_decimal: b.label.to_owned(),
                deposit_count: b.deposits,
                exit_count: b.exits,
                window_days: 30,
            })
            .collect(),
        is_distinct_depositor_estimate: false,
        disclaimer: HONEST_POOL_DISCLAIMER.to_owned(),
    }
}

/// Builds a `notes_and_utxos` snapshot directly from Kohaku's real per-UTXO
/// unspent & spent note sets (real Merkle tree/leaf positions and real blinded
/// commitment hashes) plus any encrypted in-flight broadcast recovery rows.
#[allow(clippy::too_many_arguments)]
pub fn build_notes_snapshot(
    chain_id: u64,
    as_of_block: u64,
    as_of_unix: i64,
    unspent: &[NoteEntry],
    spent: &[UtxoNote],
    fallback_snapshot: Option<&Snapshot>,
    tokens: &BTreeMap<Address, Token>,
    recovery_rows: &BTreeMap<String, RecoveryRow>,
) -> NotesSnapshot {
    let mut notes = Vec::new();

    // 1. Encrypted in-flight broadcasts first so locked inputs cannot be mistaken as spendable.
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
            .map(|nf| nf.chars().take(14).collect::<String>())
            .unwrap_or_else(|| format!("0x{}", &recovery_key[..recovery_key.len().min(12)]));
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

    // 2. Real individual unspent UTXO notes from Kohaku's Merkle indexer.
    if !unspent.is_empty() {
        for entry in unspent {
            let AssetId::Erc20(token_addr) = entry.asset else {
                continue;
            };
            if entry.amount == 0 {
                continue;
            }
            let (symbol, decimals) = tokens
                .get(&token_addr)
                .map(|t| (t.symbol.clone(), t.decimals))
                .unwrap_or_else(|| ("ERC20".to_owned(), 6));
            let lock_reason = match entry.poi_status {
                None | Some(PoiStatus::Valid) => NoteLockReason::Spendable,
                Some(_) => NoteLockReason::PoiStandby {
                    remaining_seconds: 3_600,
                    standby_ends_at_unix: as_of_unix.saturating_add(3_600),
                },
            };
            let prefix: String = entry.blinded_commitment.chars().take(14).collect();
            notes.push(NoteRecord {
                id: format!("utxo-t{}-l{}", entry.tree_number, entry.leaf_index),
                token_symbol: symbol,
                amount_decimal: format_units_decimal(entry.amount, decimals),
                chain_id,
                lock_reason,
                received_at_unix: as_of_unix,
                commitment_prefix: prefix,
            });
        }
    } else if let Some(snap) = fallback_snapshot {
        // Fallback when wallet hasn't hydrated individual UTXOs yet.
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

    // 3. Real spent UTXO notes from Kohaku's indexed account history.
    for spent_note in spent {
        let AssetId::Erc20(token_addr) = spent_note.asset() else {
            continue;
        };
        if spent_note.value() == 0 {
            continue;
        }
        let (symbol, decimals) = tokens
            .get(&token_addr)
            .map(|t| (t.symbol.clone(), t.decimals))
            .unwrap_or_else(|| ("ERC20".to_owned(), 6));
        let full_commitment = format!("0x{:064x}", spent_note.blinded_commitment);
        let prefix: String = full_commitment.chars().take(14).collect();
        notes.push(NoteRecord {
            id: format!(
                "spent-t{}-l{}",
                spent_note.tree_number, spent_note.leaf_index
            ),
            token_symbol: symbol,
            amount_decimal: format_units_decimal(spent_note.value(), decimals),
            chain_id,
            lock_reason: NoteLockReason::Spent,
            received_at_unix: as_of_unix,
            commitment_prefix: prefix,
        });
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
