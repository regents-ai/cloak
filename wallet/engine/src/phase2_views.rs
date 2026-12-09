//! Phase 2 read-model builders (`pool_stats`, `notes_and_utxos`, `activity_history`)
//! aligned with macOS Phase 2A (`ShieldedWalletAnonymity.swift`, `ShieldedWalletNotesActivity.swift`)
//! and Windows Phase 2B (`windows/src-tauri/src/shielded_wallet.rs`).

use std::collections::BTreeMap;

use alloy::{
    eips::BlockId,
    primitives::{Address, B256, U256, b256},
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
    chain::{self, Erc20},
    phase3_swap_ai::format_units_decimal,
    privacy_pools::{AssetRoute, PrivacyPoolsChainManifest},
    privacy_pools_lifecycle::PrivacyPoolsNoteRecord,
    protocol::{
        ActivityEntry, ActivitySnapshot, NoteLockReason, NoteRecord, NotesSnapshot, PoolBucketStat,
        PoolExactAmountStat, PoolSizeRangeBucket, PoolStatsSnapshot, PoolTokenStats, PoolTreeStat,
        Snapshot,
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
const RAILGUN_TREE_LEAVES: u64 = 65_536;
const MAX_EXACT_AMOUNTS_PER_TOKEN: usize = 80;
/// Year 9999-12-31T23:59:59Z — guards against corrupt block timestamps crashing UI date formatters.
pub const MAX_SAFE_UNIX_TIMESTAMP: i64 = 253_402_300_799;
const ERC20_TRANSFER_TOPIC: B256 =
    b256!("ddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef");

pub fn clamp_unix_timestamp(ts: i64) -> i64 {
    ts.clamp(0, MAX_SAFE_UNIX_TIMESTAMP)
}

fn blocks_per_day(chain_id: u64) -> u64 {
    match chain_id {
        8_453 | 137 => 43_200,
        42_161 => 345_600,
        _ => 7_200,
    }
}

#[derive(Default)]
struct ExactAcc {
    dep: i64,
    dep_30d: i64,
    exit: i64,
    exit_30d: i64,
    by_tree: BTreeMap<u32, i64>,
}

struct TokenAcc {
    symbol: String,
    decimals: u8,
    pool_balance_decimal: String,
    deposits_24h: i64,
    deposits_30d: i64,
    exits_24h: i64,
    exits_30d: i64,
    total_deposits: i64,
    total_exits: i64,
    tree_deposits: BTreeMap<u32, i64>,
    tree_max_leaf: BTreeMap<u32, u64>,
    ranges: BTreeMap<i32, (i64, i64, BTreeMap<u32, i64>)>,
    exact: BTreeMap<u128, ExactAcc>,
}

impl TokenAcc {
    fn new(symbol: &str, decimals: u8, pool_balance_decimal: String) -> Self {
        Self {
            symbol: symbol.to_owned(),
            decimals,
            pool_balance_decimal,
            deposits_24h: 0,
            deposits_30d: 0,
            exits_24h: 0,
            exits_30d: 0,
            total_deposits: 0,
            total_exits: 0,
            tree_deposits: BTreeMap::new(),
            tree_max_leaf: BTreeMap::new(),
            ranges: BTreeMap::new(),
            exact: BTreeMap::new(),
        }
    }

    fn record(&mut self, units: u128, tree: Option<u32>, max_leaf_end: Option<u64>, is_deposit: bool, is_24h: bool, is_30d: bool) {
        if units == 0 { return; }
        let key_units = quantize_units(units, self.decimals);
        if is_deposit {
            self.total_deposits += 1;
            if is_24h { self.deposits_24h += 1; }
            if is_30d { self.deposits_30d += 1; }
            if let Some(t) = tree {
                *self.tree_deposits.entry(t).or_default() += 1;
                if let Some(leaf_end) = max_leaf_end {
                    let entry = self.tree_max_leaf.entry(t).or_default();
                    *entry = (*entry).max(leaf_end);
                }
            }
        } else {
            self.total_exits += 1;
            if is_24h { self.exits_24h += 1; }
            if is_30d { self.exits_30d += 1; }
        }
        let val = units as f64 / 10f64.powi(i32::from(self.decimals));
        if val > 0.0 && val.is_finite() {
            let exp = (val.log2().floor() as i32).clamp(-16, 24);
            let r = self.ranges.entry(exp).or_default();
            if is_deposit { r.0 += 1; if let Some(t) = tree { *r.2.entry(t).or_default() += 1; } } else { r.1 += 1; }
        }
        let e = self.exact.entry(key_units).or_default();
        if is_deposit {
            e.dep += 1; if is_30d { e.dep_30d += 1; }
            if let Some(t) = tree { *e.by_tree.entry(t).or_default() += 1; }
        } else { e.exit += 1; if is_30d { e.exit_30d += 1; } }
    }

    fn into_stats(self) -> PoolTokenStats {
        let max_tree = self.tree_deposits.keys().copied().max();
        let trees = self.tree_deposits.into_iter().map(|(t, deposit_count)| {
            let is_current = Some(t) == max_tree;
            let fill_percent = if !is_current { 100 } else {
                ((self.tree_max_leaf.get(&t).copied().unwrap_or(0).saturating_mul(100)) / RAILGUN_TREE_LEAVES).min(100) as u8
            };
            PoolTreeStat { tree_number: t, deposit_count, fill_percent, is_current }
        }).collect();
        let size_ranges = self.ranges.into_iter().map(|(exp, (deposit_count, exit_count, by_tree))| PoolSizeRangeBucket {
            min_decimal: format_pow2(exp), max_decimal: format_pow2(exp + 1), deposit_count, exit_count, by_tree,
        }).collect();
        let mut exact_rows: Vec<(u128, ExactAcc)> = self.exact.into_iter().collect();
        if exact_rows.len() > MAX_EXACT_AMOUNTS_PER_TOKEN {
            exact_rows.sort_by_key(|(_, a)| std::cmp::Reverse(a.dep + a.exit));
            exact_rows.truncate(MAX_EXACT_AMOUNTS_PER_TOKEN);
        }
        exact_rows.sort_by_key(|(u, _)| *u);
        let exact_amounts = exact_rows.into_iter().map(|(u, a)| PoolExactAmountStat {
            amount_decimal: format_units_decimal(u, self.decimals),
            deposit_count: a.dep, deposit_count_30d: a.dep_30d, exit_count: a.exit, exit_count_30d: a.exit_30d,
            deposits_by_tree: a.by_tree,
        }).collect();
        PoolTokenStats {
            token_symbol: self.symbol, pool_balance_decimal: self.pool_balance_decimal,
            deposits_24h: self.deposits_24h, deposits_30d: self.deposits_30d, exits_24h: self.exits_24h, exits_30d: self.exits_30d,
            total_deposits: self.total_deposits, total_exits: self.total_exits, trees, size_ranges, exact_amounts,
        }
    }
}

fn quantize_units(units: u128, decimals: u8) -> u128 {
    let trim = decimals.saturating_sub(6);
    if trim == 0 {
        return units;
    }
    let step = 10u128.pow(u32::from(trim));
    units.saturating_add(step / 2) / step * step
}

fn format_pow2(exp: i32) -> String {
    let v = 2f64.powi(exp);
    if v >= 1.0 {
        format!("{:.0}", v)
    } else if v >= 0.01 {
        trim_decimal(&format!("{:.4}", v))
    } else {
        trim_decimal(&format!("{:.6}", v))
    }
}

struct BucketDef {
    symbol: &'static str,
    label: &'static str,
    target_units: u128,
    deposits: i64,
    exits: i64,
}

const CANONICAL_BUCKETS: &[(&str, &str, u128)] = &[
    ("USDC", "100", 100_000_000),
    ("USDC", "500", 500_000_000),
    ("USDC", "1000", 1_000_000_000),
    ("USDC", "5000", 5_000_000_000),
    ("ETH", "0.1", 100_000_000_000_000_000),
    ("ETH", "0.5", 500_000_000_000_000_000),
    ("ETH", "1", 1_000_000_000_000_000_000),
];

fn canonical_buckets() -> Vec<BucketDef> {
    CANONICAL_BUCKETS
        .iter()
        .map(|&(symbol, label, target_units)| BucketDef {
            symbol,
            label,
            target_units,
            deposits: 0,
            exits: 0,
        })
        .collect()
}

fn tally_erc20(
    buckets: &mut [BucketDef],
    addr: Address,
    usdc: Address,
    weth: Address,
    gross: u128,
    is_deposit: bool,
) {
    let sym = if addr == usdc {
        "USDC"
    } else if addr == weth {
        "ETH"
    } else {
        return;
    };
    for bucket in buckets.iter_mut().filter(|b| b.symbol == sym) {
        let max_diff = bucket.target_units.saturating_mul(BUCKET_MATCH_TOLERANCE_BPS) / 10_000;
        if gross.abs_diff(bucket.target_units) <= max_diff {
            if is_deposit { bucket.deposits += 1; } else { bucket.exits += 1; }
            return;
        }
    }
}

fn finish_pool_stats(
    chain_id: u64,
    as_of_unix: i64,
    as_of_block: u64,
    protocol: &str,
    asp_approved_leaf_count: Option<u64>,
    buckets: Vec<BucketDef>,
    tokens: Vec<PoolTokenStats>,
) -> PoolStatsSnapshot {
    PoolStatsSnapshot {
        chain_id,
        as_of_unix: clamp_unix_timestamp(as_of_unix),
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
        protocol: protocol.to_owned(),
        as_of_block,
        asp_approved_leaf_count,
        tokens,
    }
}

/// Scans REAL on-chain RAILGUN `Shield` and `Unshield` logs across ALL participants
/// in the pool via `eth_getLogs`, plus live Pool TVL, per-tree progress, log-scale
/// size distributions, and exact-amount crowds.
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
    let at = BlockId::number(head_block);
    let weth_tvl: u128 = chain::read(provider, weth, Erc20::balanceOfCall { owner: pool }, at)
        .await.ok().flatten().and_then(|v| v.try_into().ok()).unwrap_or(0);
    let usdc_tvl: u128 = chain::read(provider, usdc, Erc20::balanceOfCall { owner: pool }, at)
        .await.ok().flatten().and_then(|v| v.try_into().ok()).unwrap_or(0);
    let mut eth_acc = TokenAcc::new("ETH", 18, format_units_decimal(weth_tvl, 18));
    let mut usdc_acc = TokenAcc::new("USDC", 6, format_units_decimal(usdc_tvl, 6));

    let mut buckets = canonical_buckets();
    let start_block = head_block.saturating_sub(MAX_ONCHAIN_SCAN_SPAN).max(deployment_block);
    let day_blocks = blocks_per_day(chain_id);
    let event_sigs = vec![
        RailgunSmartWallet::Shield::SIGNATURE_HASH,
        RailgunSmartWallet::Unshield::SIGNATURE_HASH,
    ];
    let mut scan_succeeded = false;
    let mut cursor = start_block;

    while cursor <= head_block {
        let to_block = head_block.min(cursor.saturating_add(LOG_CHUNK_BLOCKS.saturating_sub(1)));
        let filter = Filter::new()
            .address(pool)
            .event_signature(event_sigs.clone())
            .from_block(cursor)
            .to_block(to_block);
        let Ok(logs) = provider.get_logs(&filter).await else {
            break;
        };
        scan_succeeded = true;
        for log in logs {
            let blk = log.block_number.unwrap_or(head_block);
            let age_blks = head_block.saturating_sub(blk);
            let is_24h = age_blks <= day_blocks;
            let is_30d = age_blks <= day_blocks.saturating_mul(30);
            if let Ok(decoded) = RailgunSmartWallet::Shield::decode_log(log.as_ref()) {
                let tree = decoded.data.treeNumber.try_into().ok();
                let start_pos: u64 = decoded.data.startPosition.try_into().unwrap_or(0);
                let leaf_end = Some(start_pos.saturating_add(decoded.data.commitments.len() as u64));
                for (idx, c) in decoded.data.commitments.iter().enumerate() {
                    if c.token.tokenType != TokenType::ERC20 {
                        continue;
                    }
                    let fee = decoded.data.fees.get(idx).copied().unwrap_or_default().try_into().unwrap_or(0u128);
                    let gross = c.value.try_into().unwrap_or(0u128).saturating_add(fee);
                    tally_erc20(&mut buckets, c.token.tokenAddress, usdc, weth, gross, true);
                    if c.token.tokenAddress == weth {
                        eth_acc.record(gross, tree, leaf_end, true, is_24h, is_30d);
                    } else if c.token.tokenAddress == usdc {
                        usdc_acc.record(gross, tree, leaf_end, true, is_24h, is_30d);
                    }
                }
            } else if let Ok(decoded) = RailgunSmartWallet::Unshield::decode_log(log.as_ref())
                && decoded.data.token.tokenType == TokenType::ERC20
            {
                let gross = decoded.data.amount.try_into().unwrap_or(0u128)
                    .saturating_add(decoded.data.fee.try_into().unwrap_or(0u128));
                tally_erc20(&mut buckets, decoded.data.token.tokenAddress, usdc, weth, gross, false);
                if decoded.data.token.tokenAddress == weth {
                    eth_acc.record(gross, None, None, false, is_24h, is_30d);
                } else if decoded.data.token.tokenAddress == usdc {
                    usdc_acc.record(gross, None, None, false, is_24h, is_30d);
                }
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
    finish_pool_stats(
        chain_id,
        as_of_unix,
        head_block,
        "railgun",
        None,
        buckets,
        vec![eth_acc.into_stats(), usdc_acc.into_stats()],
    )
}

/// Scans REAL on-chain Privacy Pools v2 `PoolVault` TVL (native ETH + ERC-20 / `ppUSDC` / `ppETH` / `ppUSDT`)
/// and ERC-20 `Transfer` deposit/exit flow logs, combined with the verified bulk ASP leaf count.
pub async fn scan_privacy_pools_v2_stats(
    provider: &DynProvider,
    manifest: &PrivacyPoolsChainManifest,
    head_block: u64,
    as_of_unix: i64,
    asp_approved_leaf_count: Option<u64>,
    local_notes: &[PrivacyPoolsNoteRecord],
) -> PoolStatsSnapshot {
    let Ok(vault_addr) = manifest.pool_vault.parse::<Address>() else {
        return build_ppv2_fallback_stats(manifest.chain_id, head_block, as_of_unix, asp_approved_leaf_count, local_notes);
    };
    let at = BlockId::number(head_block);
    let mut buckets = canonical_buckets();
    let mut token_accs: BTreeMap<String, (TokenAcc, Vec<Address>)> = BTreeMap::new();

    // 1. Native ETH TVL in PoolVault
    let native_eth_wei: u128 = provider.get_balance(vault_addr).block_id(at).await
        .ok().and_then(|v| v.try_into().ok()).unwrap_or(0);
    let mut eth_tvl_total = native_eth_wei;
    let mut eth_erc20s = Vec::new();

    for route in &manifest.asset_routes {
        match route {
            AssetRoute::DirectPoolAsset { symbol, pool_asset_address, decimals, .. } => {
                if pool_asset_address.eq_ignore_ascii_case("0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee") {
                    continue;
                }
                if let Ok(addr) = pool_asset_address.parse::<Address>() {
                    let bal: u128 = chain::read(provider, addr, Erc20::balanceOfCall { owner: vault_addr }, at)
                        .await.ok().flatten().and_then(|v| v.try_into().ok()).unwrap_or(0);
                    let sym = symbol.to_uppercase();
                    let entry = token_accs.entry(sym.clone())
                        .or_insert_with(|| (TokenAcc::new(&sym, *decimals, format_units_decimal(bal, *decimals)), Vec::new()));
                    entry.1.push(addr);
                }
            }
            AssetRoute::YieldShareWrapped { external_symbol, share_token_address, share_decimals, .. } => {
                if let Ok(addr) = share_token_address.parse::<Address>() {
                    let bal: u128 = chain::read(provider, addr, Erc20::balanceOfCall { owner: vault_addr }, at)
                        .await.ok().flatten().and_then(|v| v.try_into().ok()).unwrap_or(0);
                    let sym = external_symbol.to_uppercase();
                    if sym == "ETH" {
                        eth_tvl_total = eth_tvl_total.saturating_add(bal);
                        eth_erc20s.push(addr);
                    } else {
                        let entry = token_accs.entry(sym.clone())
                            .or_insert_with(|| (TokenAcc::new(&sym, *share_decimals, format_units_decimal(bal, *share_decimals)), Vec::new()));
                        entry.1.push(addr);
                    }
                }
            }
        }
    }
    token_accs.insert("ETH".to_owned(), (TokenAcc::new("ETH", 18, format_units_decimal(eth_tvl_total, 18)), eth_erc20s));

    // 2. Scan ERC-20 Transfer logs in/out of PoolVault across recent blocks.
    let vault_topic = B256::left_padding_from(vault_addr.as_slice());
    let start_block = head_block.saturating_sub(MAX_ONCHAIN_SCAN_SPAN).max(manifest.from_block);
    let day_blocks = blocks_per_day(manifest.chain_id);
    let mut any_events = false;

    for (sym, (acc, addrs)) in &mut token_accs {
        if addrs.is_empty() {
            continue;
        }
        let mut cursor = start_block;
        while cursor <= head_block {
            let to_block = head_block.min(cursor.saturating_add(LOG_CHUNK_BLOCKS.saturating_sub(1)));
            for is_deposit in [true, false] {
                let mut filter = Filter::new()
                    .address(addrs.clone())
                    .event_signature(ERC20_TRANSFER_TOPIC)
                    .from_block(cursor)
                    .to_block(to_block);
                filter = if is_deposit { filter.topic2(vault_topic) } else { filter.topic1(vault_topic) };
                let Ok(logs) = provider.get_logs(&filter).await else {
                    continue;
                };
                for log in logs {
                    if log.data().data.len() < 32 {
                        continue;
                    }
                    let amount: u128 = U256::from_be_slice(&log.data().data[..32]).try_into().unwrap_or(0);
                    if amount == 0 {
                        continue;
                    }
                    any_events = true;
                    let blk = log.block_number.unwrap_or(head_block);
                    let age = head_block.saturating_sub(blk);
                    acc.record(amount, None, None, is_deposit, age <= day_blocks, age <= day_blocks.saturating_mul(30));
                    let dec_scale = acc.decimals;
                    let normalized_for_bucket = if sym == "USDC" && dec_scale == 18 { amount / 1_000_000_000_000 } else { amount };
                    for b in buckets.iter_mut().filter(|b| b.symbol == *sym) {
                        let max_diff = b.target_units.saturating_mul(BUCKET_MATCH_TOLERANCE_BPS) / 10_000;
                        if normalized_for_bucket.abs_diff(b.target_units) <= max_diff {
                            if is_deposit { b.deposits += 1; } else { b.exits += 1; }
                            break;
                        }
                    }
                }
            }
            if to_block == head_block {
                break;
            }
            cursor = to_block.saturating_add(1);
        }
    }

    if !any_events && !local_notes.is_empty() {
        for note in local_notes {
            let sym = note.asset_symbol.to_uppercase();
            if let Some((acc, _)) = token_accs.get_mut(&sym) {
                let raw = if sym == "USDC" && acc.decimals == 18 { note.amount_raw.saturating_mul(1_000_000_000_000) } else { note.amount_raw };
                acc.record(raw, None, None, true, true, true);
            }
        }
    }

    let tokens = token_accs.into_values().map(|(acc, _)| acc.into_stats()).collect();
    finish_pool_stats(
        manifest.chain_id,
        as_of_unix,
        head_block,
        "privacy_pools_v2",
        asp_approved_leaf_count,
        buckets,
        tokens,
    )
}

pub fn build_ppv2_fallback_stats(
    chain_id: u64,
    as_of_block: u64,
    as_of_unix: i64,
    asp_approved_leaf_count: Option<u64>,
    notes: &[PrivacyPoolsNoteRecord],
) -> PoolStatsSnapshot {
    let mut eth_acc = TokenAcc::new("ETH", 18, "0".to_owned());
    let mut usdc_acc = TokenAcc::new("USDC", 6, "0".to_owned());
    for n in notes {
        if n.asset_symbol.eq_ignore_ascii_case("ETH") {
            eth_acc.record(n.amount_raw, None, None, true, true, true);
        } else if n.asset_symbol.eq_ignore_ascii_case("USDC") {
            usdc_acc.record(n.amount_raw, None, None, true, true, true);
        }
    }
    finish_pool_stats(
        chain_id,
        as_of_unix,
        as_of_block,
        "privacy_pools_v2",
        asp_approved_leaf_count,
        canonical_buckets(),
        vec![eth_acc.into_stats(), usdc_acc.into_stats()],
    )
}

/// Offline / fallback `pool_stats` builder anchored to recorded local activity.
/// Never claims event counts equal distinct depositors.
pub fn build_pool_stats(
    chain_id: u64,
    as_of_unix: i64,
    activity: &[ActivityEntry],
) -> PoolStatsSnapshot {
    let mut buckets = canonical_buckets();
    let mut eth_acc = TokenAcc::new("ETH", 18, "0".to_owned());
    let mut usdc_acc = TokenAcc::new("USDC", 6, "0".to_owned());
    for entry in activity {
        let sym = if entry.token_symbol.eq_ignore_ascii_case("WETH") { "ETH" } else { entry.token_symbol.as_str() };
        let is_deposit = entry.kind == "shield";
        let is_exit = matches!(entry.kind.as_str(), "unshield" | "privateAiFund");
        if let Some(bucket) = buckets
            .iter_mut()
            .find(|b| b.symbol == sym && canonical_decimal_eq(&entry.amount_decimal, b.label))
        {
            if is_deposit { bucket.deposits += 1; } else if is_exit { bucket.exits += 1; }
        }
        if is_deposit || is_exit {
            let dec = if sym == "USDC" { 6 } else { 18 };
            if let Ok(units) = crate::phase3_swap_ai::parse_decimal_to_units(&entry.amount_decimal, dec) {
                let acc = if sym == "USDC" { &mut usdc_acc } else { &mut eth_acc };
                acc.record(units, Some(0), Some(1), is_deposit, true, true);
            }
        }
    }
    finish_pool_stats(
        chain_id,
        as_of_unix,
        0,
        "railgun",
        None,
        buckets,
        vec![eth_acc.into_stats(), usdc_acc.into_stats()],
    )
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
    locked_utxos: &std::collections::BTreeSet<(u32, u32)>,
) -> NotesSnapshot {
    let as_of_unix = clamp_unix_timestamp(as_of_unix);
    let mut notes = Vec::new();
    let mut in_flight_units_by_symbol: BTreeMap<String, u128> = BTreeMap::new();

    // 1. Encrypted in-flight broadcasts first so locked inputs cannot be mistaken as spendable.
    for (recovery_key, row) in recovery_rows {
        let (token_symbol, amount_decimal, raw_units) = match &row.action {
            crate::protocol::Action::Send { token, amount, .. }
            | crate::protocol::Action::Withdraw { token, amount, .. }
            | crate::protocol::Action::Deposit { token, amount } => {
                let (sym, dec) = resolve_token_meta(token.as_deref(), tokens);
                let units = amount.parse::<u128>().unwrap_or(0);
                (sym, format_units_decimal(units, dec), units)
            }
        };
        *in_flight_units_by_symbol.entry(token_symbol.to_ascii_uppercase()).or_default() =
            in_flight_units_by_symbol
                .get(&token_symbol.to_ascii_uppercase())
                .copied()
                .unwrap_or(0)
                .saturating_add(raw_units);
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
            received_at_unix: clamp_unix_timestamp(row.created_at_unix as i64),
            commitment_prefix: prefix,
        });
    }

    let token_sym_dec = |addr: Address| {
        tokens
            .get(&addr)
            .map(|t| (t.symbol.clone(), t.decimals))
            .unwrap_or_else(|| ("ERC20".to_owned(), 6))
    };
    let poi_standby = || NoteLockReason::PoiStandby {
        remaining_seconds: 3_600,
        standby_ends_at_unix: as_of_unix.saturating_add(3_600),
    };

    // 2. Real individual unspent UTXO notes from Kohaku's Merkle indexer (skipping notes already
    // represented by an in-flight recovery row so balances/UTXOs are never double-counted).
    if !unspent.is_empty() {
        for entry in unspent {
            if locked_utxos.contains(&(entry.tree_number, entry.leaf_index)) {
                continue;
            }
            let AssetId::Erc20(token_addr) = entry.asset else { continue };
            if entry.amount == 0 { continue; }
            let (symbol, decimals) = token_sym_dec(token_addr);
            let lock_reason = match entry.poi_status {
                None | Some(PoiStatus::Valid) => NoteLockReason::Spendable,
                Some(_) => poi_standby(),
            };
            notes.push(NoteRecord {
                id: format!("utxo-t{}-l{}", entry.tree_number, entry.leaf_index),
                token_symbol: symbol,
                amount_decimal: format_units_decimal(entry.amount, decimals),
                chain_id,
                lock_reason,
                received_at_unix: as_of_unix,
                commitment_prefix: entry.blinded_commitment.chars().take(14).collect(),
            });
        }
    } else if let Some(snap) = fallback_snapshot {
        for row in &snap.private {
            let locked_raw = in_flight_units_by_symbol
                .get(&row.symbol.to_ascii_uppercase())
                .copied()
                .unwrap_or(0);
            for (kind, id_prefix, raw, lock_reason) in [
                ("avail", "spendable", &row.available, NoteLockReason::Spendable),
                ("poi", "poi-standby", &row.pending, poi_standby()),
            ] {
                let raw_units = raw.parse::<u128>().unwrap_or(0);
                let units = if kind == "avail" {
                    raw_units.saturating_sub(locked_raw)
                } else {
                    raw_units
                };
                if units > 0 {
                    notes.push(NoteRecord {
                        id: format!("{id_prefix}-{}-{as_of_block}", row.symbol.to_lowercase()),
                        token_symbol: row.symbol.clone(),
                        amount_decimal: format_units_decimal(units, row.decimals),
                        chain_id,
                        lock_reason,
                        received_at_unix: as_of_unix,
                        commitment_prefix: short_commitment_tag(chain_id, &row.token, kind, as_of_block),
                    });
                }
            }
        }
    }

    // 3. Real spent UTXO notes from Kohaku's indexed account history.
    for spent_note in spent {
        let AssetId::Erc20(token_addr) = spent_note.asset() else { continue };
        if spent_note.value() == 0 { continue; }
        let (symbol, decimals) = token_sym_dec(token_addr);
        let full_commitment = format!("0x{:064x}", spent_note.blinded_commitment);
        notes.push(NoteRecord {
            id: format!("spent-t{}-l{}", spent_note.tree_number, spent_note.leaf_index),
            token_symbol: symbol,
            amount_decimal: format_units_decimal(spent_note.value(), decimals),
            chain_id,
            lock_reason: NoteLockReason::Spent,
            received_at_unix: as_of_unix,
            commitment_prefix: full_commitment.chars().take(14).collect(),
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
    let mut ordered: Vec<ActivityEntry> = entries
        .iter()
        .cloned()
        .map(|mut e| {
            e.timestamp_unix = clamp_unix_timestamp(e.timestamp_unix);
            e
        })
        .collect();
    ordered.sort_by_key(|b| std::cmp::Reverse(b.timestamp_unix));
    ActivitySnapshot {
        chain_id,
        as_of_unix: clamp_unix_timestamp(as_of_unix),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{privacy_pools_lifecycle::PrivacyPoolsNoteStatus, protocol::BroadcastMode};

    #[test]
    fn timestamp_clamping_and_rich_pool_analytics_cover_railgun_and_ppv2() {
        assert_eq!(clamp_unix_timestamp(-99), 0);
        assert_eq!(clamp_unix_timestamp(i64::MAX), MAX_SAFE_UNIX_TIMESTAMP);
        assert_eq!(clamp_unix_timestamp(1_796_600_000), 1_796_600_000);
        let act = vec![ActivityEntry {
            id: "1".into(), kind: "shield".into(), token_symbol: "ETH".into(), amount_decimal: "0.5".into(),
            fee_decimal: "0".into(), status: "confirmed".into(), timestamp_unix: i64::MAX,
            tx_hash: "0x1".into(), counterparty_label: "pool".into(), broadcast_mode: BroadcastMode::SelfEoa,
        }];
        let rg = build_pool_stats(1, i64::MAX, &act);
        assert_eq!((rg.protocol.as_str(), rg.as_of_unix), ("railgun", MAX_SAFE_UNIX_TIMESTAMP));
        let eth = rg.tokens.iter().find(|t| t.token_symbol == "ETH").unwrap();
        assert_eq!((eth.total_deposits, eth.exact_amounts.len(), eth.size_ranges.len(), eth.trees.len()), (1, 1, 1, 1));
        assert_eq!(build_activity_snapshot(1, i64::MAX, &act).entries[0].timestamp_unix, MAX_SAFE_UNIX_TIMESTAMP);
        let pp_notes = vec![PrivacyPoolsNoteRecord {
            commitment: "0xaa".into(), nullifier: "0xbb".into(), label: "1".into(), asset_symbol: "USDC".into(),
            pool_asset_address: "0x4a5B11c3898367664D94B43bE1DcEA163BB1D094".into(), amount_raw: 100_000_000,
            status: PrivacyPoolsNoteStatus::AspApprovedSpendable, deposit_tx_hash: None, created_at_unix: 100,
        }];
        let pp = build_ppv2_fallback_stats(8453, 55_000_000, 1_796_600_000, Some(1_234), &pp_notes);
        assert_eq!((pp.protocol.as_str(), pp.asp_approved_leaf_count, pp.as_of_block), ("privacy_pools_v2", Some(1_234), 55_000_000));
        let usdc = pp.tokens.iter().find(|t| t.token_symbol == "USDC").unwrap();
        assert_eq!((usdc.total_deposits, usdc.exact_amounts[0].amount_decimal.as_str()), (1, "100"));
    }

    #[test]
    fn build_notes_snapshot_does_not_double_count_recovery_row_utxos() {
        let usdc_addr: Address = "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".parse().unwrap();
        let tokens = BTreeMap::from([(usdc_addr, Token { symbol: "USDC".into(), decimals: 6 })]);
        let mut recovery_rows = BTreeMap::new();
        recovery_rows.insert("rk-1".to_owned(), RecoveryRow {
            action: crate::protocol::Action::Send {
                token: Some(usdc_addr.to_checksum(None)),
                amount: "50000000".into(),
                to: "0zk1dest".into(),
            },
            mode: BroadcastMode::SelfEoa,
            tree: 0,
            nullifiers: vec!["0x11".into()],
            broadcaster_url: None,
            fee_cap: None,
            created_at_unix: 1000,
            expected_tx_hash: None,
        });
        let unspent = vec![
            NoteEntry {
                asset: AssetId::Erc20(usdc_addr),
                poi_status: Some(PoiStatus::Valid),
                amount: 50_000_000,
                tree_number: 0,
                leaf_index: 3,
                blinded_commitment: "0xaaaa".into(),
                commitment_type: kohaku_railgun::poi::types::BlindedCommitmentType::Transact,
                memo: String::new(),
            },
            NoteEntry {
                asset: AssetId::Erc20(usdc_addr),
                poi_status: Some(PoiStatus::Valid),
                amount: 25_000_000,
                tree_number: 0,
                leaf_index: 4,
                blinded_commitment: "0xbbbb".into(),
                commitment_type: kohaku_railgun::poi::types::BlindedCommitmentType::Transact,
                memo: String::new(),
            },
        ];
        let locked = std::collections::BTreeSet::from([(0, 3)]);
        let snap = build_notes_snapshot(1, 100, 1000, &unspent, &[], None, &tokens, &recovery_rows, &locked);
        assert_eq!(snap.notes.len(), 2, "locked utxo (0, 3) must not be duplicated alongside recovery row");
        assert!(snap.notes.iter().any(|n| n.id == "inflight-rk-1"));
        assert!(snap.notes.iter().any(|n| n.id == "utxo-t0-l4"));
        assert!(!snap.notes.iter().any(|n| n.id == "utxo-t0-l3"));

        // Fallback snapshot also subtracts in-flight amount instead of double-counting.
        let fb = Snapshot {
            block: 100,
            private: vec![crate::protocol::PrivateBalance {
                token: usdc_addr.to_checksum(None),
                symbol: "USDC".into(),
                decimals: 6,
                available: "75000000".into(),
                pending: "0".into(),
            }],
            public: Vec::new(),
        };
        let fb_snap = build_notes_snapshot(1, 100, 1000, &[], &[], Some(&fb), &tokens, &recovery_rows, &locked);
        let spendable = fb_snap.notes.iter().find(|n| matches!(n.lock_reason, NoteLockReason::Spendable)).unwrap();
        assert_eq!(spendable.amount_decimal, "25");
    }
}
