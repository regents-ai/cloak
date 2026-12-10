//! Unified anti-footgun privacy guardrail engine and offline split/delay planner.

use std::collections::BTreeSet;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum LinkabilityRisk { Low, Medium, High }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum GuardrailSeverity { Good, Caution, HighRisk }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum GuardrailAction { Deposit, Withdraw, PrivateTransfer, Ragequit, BridgeIn, FundAi }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PersonaAddress { pub label: String, pub address: String }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct OwnDepositSignal { pub amount: f64, pub timestamp_unix: i64, #[serde(default)] pub depositor_address: Option<String>, #[serde(default)] pub pool_leaves_at_deposit: Option<u64> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct OwnExitSignal { pub amount: f64, pub timestamp_unix: i64 }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PoolBucketCount { pub amount: f64, pub label: String, pub deposit_count: u64, pub exit_count: u64 }
fn default_true() -> bool { true }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct GuardrailInput {
    pub action: GuardrailAction, pub token_symbol: String, pub amount: f64,
    #[serde(default)] pub available_balance: Option<f64>, #[serde(default)] pub recipient_address: Option<String>,
    #[serde(default)] pub own_deposit_address: Option<String>, #[serde(default)] pub known_personas: Vec<PersonaAddress>,
    #[serde(default)] pub own_deposits: Vec<OwnDepositSignal>, #[serde(default)] pub recent_exits: Vec<OwnExitSignal>,
    #[serde(default)] pub pool_buckets: Vec<PoolBucketCount>, #[serde(default)] pub current_pool_leaves: Option<u64>,
    #[serde(default = "default_true")] pub uses_relayer: bool, #[serde(default = "default_true")] pub via_tor: bool,
    #[serde(default)] pub cross_wallet_gas_sponsor: Option<String>, pub now_unix: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct GuardrailFinding { pub code: String, pub severity: GuardrailSeverity, pub title: String, pub detail: String }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CleanBucketSuggestion { pub suggested_amount: String, pub remainder_formatted: Option<String>, pub crowd_count: u64 }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct GuardrailReport {
    pub risk: LinkabilityRisk, pub requires_explicit_ack: bool, pub findings: Vec<GuardrailFinding>,
    pub suggested_bucket: Option<CleanBucketSuggestion>, pub recommended_wait_hours: Option<u32>, pub intervening_deposits: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct OfflineScheduleLeg { pub leg_index: usize, pub amount: String, pub wait_hours_from_prev: u32, pub note: String }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct OfflinePrivacySchedule {
    pub token_symbol: String, pub legs: Vec<OfflineScheduleLeg>, pub unshielded_remainder: Option<String>, pub total_wait_hours: u32,
    #[serde(default)] pub total_legs_needed: usize, #[serde(default)] pub truncated_cycles_note: Option<String>,
}

const DEFAULT_USD_BUCKETS: &[f64] = &[5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0];
const DEFAULT_ETH_BUCKETS: &[f64] = &[0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0];
fn clip_label(raw: &str, max_chars: usize) -> String { let t = raw.trim(); if t.chars().count() <= max_chars { t.to_owned() } else { format!("{}…", t.chars().take(max_chars.saturating_sub(1)).collect::<String>()) } }

pub fn format_asset_amount(val: f64, symbol: &str) -> String {
    let places = if matches!(symbol.trim().to_ascii_uppercase().as_str(), "ETH" | "WETH" | "ZEC" | "POL") { 4 } else { 2 };
    let mut s = format!("{val:.places$}");
    if s.contains('.') { while s.ends_with('0') { s.pop(); } if s.ends_with('.') { s.pop(); } }
    if places == 2 && !s.contains('.') && val.fract().abs() > 1e-6 { format!("{val:.2}") } else { s }
}
fn default_buckets(sym: &str) -> Vec<PoolBucketCount> {
    let list = if matches!(sym.trim().to_ascii_uppercase().as_str(), "ETH" | "WETH") { DEFAULT_ETH_BUCKETS } else { DEFAULT_USD_BUCKETS };
    list.iter().map(|&a| PoolBucketCount { amount: a, label: format_asset_amount(a, sym), deposit_count: 10, exit_count: 10 }).collect()
}
pub fn suggest_clean_bucket(amount: f64, symbol: &str, live: &[PoolBucketCount], is_exit: bool) -> Option<CleanBucketSuggestion> {
    if !amount.is_finite() || amount <= 0.0 { return None; }
    let sym = symbol.trim().to_ascii_uppercase();
    let pool = if live.is_empty() { default_buckets(&sym) } else { live.to_vec() };
    let mut pop: Vec<&PoolBucketCount> = pool.iter().filter(|b| b.amount > 0.0 && (if is_exit { b.exit_count.max(b.deposit_count) } else { b.deposit_count }) >= 5).collect();
    if pop.is_empty() { pop = pool.iter().filter(|b| b.amount > 0.0).collect(); }
    if pop.iter().any(|b| (b.amount - amount).abs() <= (amount * 0.005).max(1e-9)) { return None; }
    pop.sort_by(|a, b| a.amount.total_cmp(&b.amount));
    let c = pop.iter().rev().find(|b| b.amount <= amount).copied()?;
    let (rem, eps) = (amount - c.amount, if matches!(sym.as_str(), "ETH" | "WETH") { 1e-4 } else { 0.005 });
    Some(CleanBucketSuggestion { suggested_amount: format_asset_amount(c.amount, &sym), remainder_formatted: (rem > eps).then(|| format!("{} {sym}", format_asset_amount(rem, &sym))), crowd_count: if is_exit { c.exit_count.max(c.deposit_count) } else { c.deposit_count } })
}
pub fn evaluate_privacy_guardrails(input: &GuardrailInput) -> GuardrailReport {
    let (mut findings, mut risk, mut ack, mut wait_hours, mut min_int) = (Vec::new(), LinkabilityRisk::Low, false, None, None);
    let mut bump = |sev: GuardrailSeverity, code: &str, title: String, detail: String, need_ack: bool| {
        if sev == GuardrailSeverity::HighRisk { risk = LinkabilityRisk::High; } else if sev == GuardrailSeverity::Caution && risk == LinkabilityRisk::Low { risk = LinkabilityRisk::Medium; }
        ack |= need_ack; findings.push(GuardrailFinding { code: code.into(), severity: sev, title, detail });
    };
    let (is_exit, sym) = (matches!(input.action, GuardrailAction::Withdraw | GuardrailAction::Ragequit | GuardrailAction::FundAi), input.token_symbol.trim().to_ascii_uppercase());
    if !input.via_tor { bump(GuardrailSeverity::Caution, "clearnet_transport", "Direct connection (Tor off)".into(), "RPC and relayers can see your IP alongside tx timing.".into(), false); }
    if let Some(sp) = input.cross_wallet_gas_sponsor.as_deref().filter(|s| !s.trim().is_empty()) { bump(GuardrailSeverity::HighRisk, "cross_wallet_gas_sponsor", format!("Cross-persona gas sponsor ({sp})"), "Paying gas from another Cloak wallet permanently clusters Work, Cloud, and Private Funds on-chain.".into(), true); }
    if input.action == GuardrailAction::Ragequit { bump(GuardrailSeverity::HighRisk, "ragequit_public_exit", "Ragequit publicly exits to depositor".into(), "Ragequit bypasses ASP privacy and publicly links this note to your original deposit address.".into(), true); }
    else if is_exit && !input.uses_relayer { bump(GuardrailSeverity::HighRisk, "self_eoa_gas_broadcast", "Self-broadcast exposes your public EOA".into(), "Paying exit gas from your public wallet links it on-chain. Use a relayer or pinned broadcaster.".into(), true); }
    if is_exit && input.action != GuardrailAction::Ragequit && let Some(rcpt) = input.recipient_address.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if input.own_deposit_address.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(rcpt)) { bump(GuardrailSeverity::HighRisk, "self_address_collision", "Withdrawing back to your deposit address".into(), "Exiting to your deposit EOA directly links deposit and withdrawal. Generate a fresh address.".into(), true); }
        else if let Some(p) = input.known_personas.iter().find(|p| p.address.eq_ignore_ascii_case(rcpt)) { let lbl = clip_label(&p.label, 40); bump(GuardrailSeverity::HighRisk, "cross_persona_collision", format!("Destination is your {lbl} wallet"), format!("Withdrawing straight into {lbl} links this exit to that Cloak persona. Use a fresh address."), true); }
    }
    let sug = matches!(input.action, GuardrailAction::Deposit | GuardrailAction::Withdraw | GuardrailAction::BridgeIn | GuardrailAction::FundAi).then(|| suggest_clean_bucket(input.amount, &sym, &input.pool_buckets, is_exit)).flatten();
    let crowd: u64 = input.pool_buckets.iter().filter(|b| (b.amount - input.amount).abs() <= (input.amount * 0.005).max(1e-9)).map(|b| if is_exit { b.exit_count.max(b.deposit_count) } else { b.deposit_count }).sum();
    if let Some(ref s) = sug {
        let sev = if !input.pool_buckets.is_empty() && crowd <= 1 { GuardrailSeverity::HighRisk } else { GuardrailSeverity::Caution };
        bump(sev, "uncommon_amount", "Uncommon amount stands out".into(), format!("{} {sym} is easy to correlate. Snap to {} {sym}{}.", format_asset_amount(input.amount, &sym), s.suggested_amount, s.remainder_formatted.as_deref().map(|r| format!(" (keep {r} as change)")).unwrap_or_default()), sev == GuardrailSeverity::HighRisk && is_exit);
    }
    if is_exit && input.available_balance.is_some_and(|a| a > 0.0 && input.amount >= a * 0.98) && sug.is_some() { bump(GuardrailSeverity::Caution, "jagged_full_exit", "Withdrawing full jagged balance".into(), "Exiting 100% of an odd balance skips change notes. Withdraw a round bucket and leave change shielded.".into(), false); }
    if is_exit && input.amount > 0.0 {
        let w5 = |a: f64, b: f64| b > 0.0 && (a - b).abs() <= b * 0.05;
        let band = input.pool_buckets.iter().filter(|b| w5(b.amount, input.amount)).map(|b| b.deposit_count).sum::<u64>().saturating_sub(1);
        let (mut m_dep, mut sub) = (input.own_deposits.iter().find(|d| w5(input.amount, d.amount)), false);
        if m_dep.is_none() && input.own_deposits.len() >= 2 {
            let n = input.own_deposits.len().min(12);
            'o: for i in 0..n { for j in (i + 1)..n { let s2 = input.own_deposits[i].amount + input.own_deposits[j].amount; if w5(input.amount, s2) { sub = true; m_dep = Some(&input.own_deposits[j]); break 'o; } for k in (j + 1)..n { if w5(input.amount, s2 + input.own_deposits[k].amount) { sub = true; m_dep = Some(&input.own_deposits[k]); break 'o; } } } }
        }
        if let Some(d) = m_dep {
            let na = input.pool_buckets.is_empty() || band < 20;
            bump(if na { GuardrailSeverity::HighRisk } else { GuardrailSeverity::Caution }, if sub { "subset_sum_round_trip" } else { "exact_round_trip" }, if sub { "Exit matches sum of recent deposits".into() } else { format!("Exit matches your {} {sym} deposit (±5%)", format_asset_amount(d.amount, &sym)) }, format!("Only ~{band} other deposits fall in this ±5% band. Split or snap to a busier bucket."), na);
        }
        if input.recent_exits.iter().any(|ex| (0..=86_400).contains(&(input.now_unix - ex.timestamp_unix)) && input.own_deposits.iter().any(|d| w5(input.amount + ex.amount, d.amount))) {
            bump(GuardrailSeverity::HighRisk, "split_exit_round_trip", "Split exit reconstructs your prior deposit".into(), "Combining this withdrawal with another exit within 24h reproduces one of your deposits.".into(), true);
        }
        if let Some(newest) = input.own_deposits.iter().max_by_key(|d| d.timestamp_unix) {
            let age = (input.now_unix - newest.timestamp_unix).max(0);
            let inter = match (input.current_pool_leaves, newest.pool_leaves_at_deposit) { (Some(c), Some(at)) if c >= at => Some(c - at), _ => None };
            min_int = inter;
            if age < 6 * 3600 || inter.is_some_and(|n| n < 15) {
                wait_hours = Some(if age < 6 * 3600 { 12 } else { 24 });
                let age_lbl = if age < 3600 { format!("{}m", (age / 60).max(1)) } else if age % 3600 >= 60 { format!("{}h {}m", age / 3600, (age % 3600) / 60) } else { format!("{}h", age / 3600) };
                bump(GuardrailSeverity::HighRisk, "cooldown_too_soon", format!("Withdrawing only {age_lbl} after depositing"), format!("Recent deposit timing{} makes correlation easy. Wait 12–36h or 15+ newer deposits.", inter.map(|n| format!(" and only {n} newer deposits")).unwrap_or_default()), true);
            } else if age < 24 * 3600 { wait_hours = Some(24 - (age / 3600) as u32); bump(GuardrailSeverity::Caution, "cooldown_window", "Deposit is under 24 hours old".into(), "Waiting 24h+ with random jitter improves timing anonymity.".into(), false); }
        }
        let deps: BTreeSet<String> = input.own_deposits.iter().filter_map(|d| d.depositor_address.as_deref()).map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
        if deps.len() >= 2 && input.amount > input.own_deposits.iter().map(|d| d.amount).fold(0.0_f64, f64::max) * 1.005 {
            bump(GuardrailSeverity::Caution, "cross_depositor_merge", "Spend merges notes from multiple deposit addresses".into(), "Combining notes funded by different public EOAs links those depositors. Exit per-note separately.".into(), false);
        }
    }
    GuardrailReport { risk, requires_explicit_ack: ack, findings, suggested_bucket: sug, recommended_wait_hours: wait_hours, intervening_deposits: min_int }
}
pub fn plan_offline_privacy_schedule(total: f64, symbol: &str, live: &[PoolBucketCount], seed_unix: i64) -> OfflinePrivacySchedule {
    let sym = symbol.trim().to_ascii_uppercase();
    let pool = if live.is_empty() { default_buckets(&sym) } else { live.to_vec() };
    let mut denoms: Vec<f64> = pool.iter().filter(|b| b.amount > 0.0).map(|b| b.amount).collect();
    denoms.sort_by(|a, b| b.total_cmp(a)); denoms.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
    let (mut rem, mut legs, mut total_wait, mut scheduled) = (total.max(0.0), Vec::new(), 0u32, 0.0_f64);
    let mut st = (seed_unix as u64).wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    for &d in &denoms {
        while rem + 1e-9 >= d && legs.len() < 8 {
            st = st.wrapping_mul(6364136223846793005).wrapping_add(1);
            let wait = if legs.is_empty() { 0 } else { 6 + ((st >> 32) % 25) as u32 };
            total_wait = total_wait.saturating_add(wait); scheduled += d;
            legs.push(OfflineScheduleLeg { leg_index: legs.len() + 1, amount: format_asset_amount(d, &sym), wait_hours_from_prev: wait, note: if legs.is_empty() { "Initial popular-bucket leg (fresh address)".into() } else { format!("Wait ~{wait}h with jitter before next leg") } });
            rem -= d;
        }
    }
    let eps = if matches!(sym.as_str(), "ETH" | "WETH") { 1e-4 } else { 0.005 };
    let (mut extra_legs, mut tail_rem) = (0usize, rem);
    for &d in &denoms { if tail_rem + 1e-9 >= d { let k = ((tail_rem + 1e-9) / d).floor() as usize; extra_legs = extra_legs.saturating_add(k); tail_rem -= (k as f64) * d; } }
    let total_legs_needed = legs.len().saturating_add(extra_legs);
    let truncated_cycles_note = (extra_legs > 0).then(|| format!("Showing first {} legs ({} {sym}) of {} total legs (~{} cycles). Repeat across spaced cycles rather than leaving {} {sym} unshielded.", legs.len(), format_asset_amount(scheduled, &sym), total_legs_needed, total_legs_needed.div_ceil(8), format_asset_amount(rem, &sym)));
    OfflinePrivacySchedule { token_symbol: sym.clone(), legs, unshielded_remainder: (tail_rem > eps).then(|| format!("{} {sym}", format_asset_amount(tail_rem, &sym))), total_wait_hours: total_wait, total_legs_needed, truncated_cycles_note }
}
