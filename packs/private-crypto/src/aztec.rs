//! Pure Aztec, `zk.money` v6, Oxide, and Revolut zkTLS data, validation, and formatting adapters.

use cloak_core::aztec::{
    AztecActionGraph, AztecActionState, AztecNetwork, AztecZkTlsHandoffSession, AztecZkTlsStatus,
    ZkMoneyHandleLookup, ZkMoneyInspectedLink, ZkMoneyOxideVerification,
};
use cloak_pack_sdk::json_util::{js, ju};
use cloak_pack_sdk::path_safety::middle_truncate;
use cloak_pack_sdk::view_model::ViewTone;
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AztecHelperHeader {
    pub account_address: Option<String>,
    pub account_type: Option<String>,
    pub synced_block: Option<u64>,
    pub needs_reconcile: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AztecHandoffRowStatus {
    pub effective: AztecZkTlsStatus,
    pub on_network: bool,
    pub pending_note: bool,
    pub can_approve: bool,
    pub claim_id: Option<String>,
    pub badge: String,
}

pub fn validate_backup_passphrase(passphrase: &str) -> Result<(), &'static str> {
    if passphrase.len() < 12 {
        return Err("Backup passphrase must be at least 12 characters.");
    }
    Ok(())
}

pub fn validate_send_draft(recipient: &str, amount_atomic: &str) -> Result<(), &'static str> {
    if recipient.trim().is_empty() || amount_atomic.trim().is_empty() {
        return Err("Enter a recipient address (or resolved zk.money handle) and atomic amount.");
    }
    Ok(())
}

pub fn resolve_backup_filename(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "aztec-wallet.cloakaztec"
    } else {
        trimmed
    }
}

pub fn parse_fiat_minor_cents(raw: &str) -> Result<i64, String> {
    let t = raw.trim();
    let (w, f) = t.split_once('.').unwrap_or((t, "00"));
    let ok = !w.is_empty()
        && w.bytes().all(|b| b.is_ascii_digit())
        && f.bytes().all(|b| b.is_ascii_digit())
        && f.len() <= 2;
    if !ok {
        return Err("Enter a valid fiat amount with up to 2 decimal places (e.g. 50.00).".into());
    }
    let whole: i64 = w.parse().map_err(|_| "Amount out of range.")?;
    let cents: i64 = format!("{f:0<2}").parse().map_err(|_| "Invalid cents.")?;
    whole
        .checked_mul(100)
        .and_then(|v| v.checked_add(cents))
        .ok_or_else(|| "Amount overflow.".into())
}

pub fn parse_dai_request_atomic(raw: &str) -> u128 {
    raw.trim()
        .parse::<u128>()
        .unwrap_or(0)
        .saturating_mul(10u128.pow(18))
}

pub fn pending_handoff_count(sessions: &[AztecZkTlsHandoffSession], now_ts: i64) -> usize {
    sessions
        .iter()
        .filter(|h| !h.effective_status(now_ts).is_terminal())
        .count()
}

pub fn count_funded_atomic<'a>(amounts: impl IntoIterator<Item = &'a str>) -> usize {
    amounts
        .into_iter()
        .filter(|raw| raw.trim().parse::<u128>().unwrap_or(0) > 0)
        .count()
}

pub fn companion_status_label(
    online: bool,
    locked: bool,
    helper_staged: bool,
    pxe_ready: bool,
) -> &'static str {
    match (online, locked, helper_staged, pxe_ready) {
        (false, _, _, _) => "offline",
        (_, true, _, _) => "locked",
        (_, _, false, _) => "pack_pending",
        (_, _, _, true) => "ready",
        _ => "not_configured",
    }
}

pub fn extract_helper_header(val: &Value) -> AztecHelperHeader {
    let needs_reconcile = val
        .get("status")
        .and_then(Value::as_str)
        .map(|st| matches!(st, "reconciling" | "outcome_unknown"));
    AztecHelperHeader {
        account_address: js(val, "accountAddress"),
        account_type: js(val, "accountType"),
        synced_block: ju(val, "syncedBlock"),
        needs_reconcile,
    }
}

pub fn action_graph_tone(phase_tone: &str) -> ViewTone {
    match phase_tone {
        "positive" => ViewTone::LiveGreen,
        "warning" => ViewTone::SecurityOrange,
        _ => ViewTone::InfoBlue,
    }
}

pub fn blocked_action_summaries(graph: &AztecActionGraph, limit: usize) -> Vec<String> {
    graph
        .nodes
        .iter()
        .filter(|n| n.state == AztecActionState::Blocked)
        .take(limit)
        .map(|n| format!("{}: {}", n.title, n.unblock_hint))
        .collect()
}

pub fn format_account_summary(
    account_address: Option<&str>,
    account_type: Option<&str>,
    synced_block: u64,
    has_wallet: bool,
) -> String {
    match account_address {
        Some(addr) => {
            let ty = account_type.unwrap_or("schnorr");
            format!(
                "{} · {ty} · Block {synced_block}",
                middle_truncate(addr, 24)
            )
        }
        None if has_wallet => "Encrypted SQLCipher Aztec wallet on disk (locked).".into(),
        None => "No Aztec account created yet on this network.".into(),
    }
}

pub fn format_oxide_summary(oxide: Option<&ZkMoneyOxideVerification>) -> String {
    match oxide {
        Some(o) if o.pcr0_matches_on_chain => {
            let rv = o
                .portal_rollup_version
                .map_or_else(|| "?".into(), |v| v.to_string());
            format!(
                "Verified PCR0 {} · Rollup {rv}",
                middle_truncate(&o.on_chain_pcr0_hash_hex, 18)
            )
        }
        Some(o) => format!(
            "PCR0 MISMATCH ({})",
            middle_truncate(&o.on_chain_pcr0_hash_hex, 18)
        ),
        None => "Not verified yet · Checks Ethereum L1 TeeRegistry & DAI Portal over Tor.".into(),
    }
}

pub fn format_handle_lookup(lookup: &ZkMoneyHandleLookup) -> (String, String) {
    match lookup {
        ZkMoneyHandleLookup::Available {
            handle,
            name_hash_hex,
            ..
        } => (
            format!("{handle} — Available"),
            format!("ENS node {}", middle_truncate(name_hash_hex, 22)),
        ),
        ZkMoneyHandleLookup::ClaimedUnregistered {
            handle,
            l1_oxide_account,
            ..
        } => (
            format!("{handle} — Claimed (No L2 metadata)"),
            format!("L1 Oxide account {}", middle_truncate(l1_oxide_account, 22)),
        ),
        ZkMoneyHandleLookup::Resolved {
            handle,
            l2_address,
            rollup_version,
            is_current_rollup,
            ..
        } => {
            let yn = if *is_current_rollup { "Yes" } else { "No" };
            let l2 = middle_truncate(l2_address, 26);
            (
                format!("{handle} — Resolved (Rollup {rollup_version})"),
                format!("L2 {l2} · Current v6: {yn} (loaded into Send recipient)"),
            )
        }
    }
}

pub fn format_inspected_link(link: &ZkMoneyInspectedLink) -> String {
    match link {
        ZkMoneyInspectedLink::PaymentRequest(q) => {
            let sym = q.token_symbol.as_deref().unwrap_or("DAI");
            format!(
                "Request v{} · To {} · {} atomic {sym} · Net {}",
                q.format, q.requester_tag, q.amount_atomic, q.network_id
            )
        }
        ZkMoneyInspectedLink::Paylink(p) => {
            let v6 = if p.rollup_matches_v6 { "Yes" } else { "No" };
            format!(
                "Paylink ({}) · Chain {} · Rollup {} · v6 match: {v6}",
                p.paylink_type, p.chain_id, p.rollup_version
            )
        }
    }
}

pub fn classify_handoff_row(
    h: &AztecZkTlsHandoffSession,
    active_net: AztecNetwork,
    acct_open: bool,
    now_ts: i64,
) -> AztecHandoffRowStatus {
    let effective = h.effective_status(now_ts);
    let on_network = h.network == active_net.wire_name();
    let pending_note = effective == AztecZkTlsStatus::ProvingAztecNote;
    let badge = if !on_network {
        format!("Switch to {} to continue.", h.network)
    } else if !acct_open && !effective.is_terminal() {
        "Open your Aztec account to continue.".into()
    } else if pending_note && h.can_claim() {
        "Deposit prepared. Claim it on Aztec to finish.".into()
    } else if pending_note {
        "Claim unconfirmed. Check the original deposit before taking further action.".into()
    } else if h.local_proof_verified {
        let ta = h
            .verified_trust_anchor
            .as_deref()
            .unwrap_or(h.zk_tls_scheme.display_label());
        format!("Cryptographically Verified · {ta}")
    } else {
        format!("{} · Awaiting verified proof", effective.display_label())
    };
    let claim_id = h.claim_id.clone().filter(|_| h.can_claim());
    let can_approve =
        h.local_proof_verified && effective == AztecZkTlsStatus::AwaitingDesktopApproval;
    AztecHandoffRowStatus {
        effective,
        on_network,
        pending_note,
        can_approve,
        claim_id,
        badge,
    }
}
