//! Pure POIDH v3 constants, ETH/wei parsing, RPC egress policy, formatting,
//! and prepared-transaction execution helpers extracted from `cloak-desktop`.

use cloak_core::poidh::{
    PoidhExecuteTxRequest, PoidhFeedItem, PoidhFeedSort, PoidhNetwork, PoidhOpStatus,
    PoidhPinningProvider, PoidhRpcPolicy, PoidhTxAction, evaluate_poidh_egress,
    execute_prepared_poidh_tx,
};
use cloak_core::privacy_shield::PrivacyShieldPolicy;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::read_bounded_regular_file_if_present;
use cloak_pack_sdk::json_util::js;
use serde_json::Value;
use std::path::Path;

pub const NETWORKS: [(PoidhNetwork, &str); 3] = [
    (PoidhNetwork::Ethereum, "Ethereum"),
    (PoidhNetwork::Base, "Base"),
    (PoidhNetwork::Arbitrum, "Arbitrum"),
];

pub const FEED_NETS: [(Option<PoidhNetwork>, &str); 4] = [
    (None, "All"),
    (Some(PoidhNetwork::Ethereum), "Ethereum"),
    (Some(PoidhNetwork::Base), "Base"),
    (Some(PoidhNetwork::Arbitrum), "Arbitrum"),
];

pub const SORTS: [(PoidhFeedSort, &str); 3] = [
    (PoidhFeedSort::Newest, "Newest"),
    (PoidhFeedSort::HighestReward, "Highest Reward"),
    (PoidhFeedSort::ZeroClaimsFirst, "Zero Claims"),
];

pub const TYPES: [(bool, &str); 2] = [(true, "Open (Multiplayer)"), (false, "Solo")];

pub const PROVIDERS: [(PoidhPinningProvider, &str); 2] = [
    (PoidhPinningProvider::PinataJwt, "Pinata (JWT)"),
    (PoidhPinningProvider::LocalKubo, "Local Kubo"),
];

#[derive(Clone, Copy)]
pub enum BountyOp {
    Accept(u64),
    SubmitVote(u64),
    Vote(bool),
    Resolve,
    Withdraw,
    CancelSolo,
    CancelOpen,
    Refund,
}

impl BountyOp {
    pub fn into_action(self, bounty_url: String) -> PoidhTxAction {
        use PoidhTxAction::*;
        match self {
            Self::Accept(claim_id) => AcceptClaim {
                bounty_url,
                claim_id,
            },
            Self::SubmitVote(claim_id) => SubmitClaimForVote {
                bounty_url,
                claim_id,
            },
            Self::Vote(vote_yes) => VoteClaim {
                bounty_url,
                vote_yes,
            },
            Self::Resolve => ResolveVote { bounty_url },
            Self::Withdraw => WithdrawFromOpenBounty { bounty_url },
            Self::CancelSolo => CancelSoloBounty { bounty_url },
            Self::CancelOpen => CancelOpenBounty { bounty_url },
            Self::Refund => ClaimRefundFromCancelledOpenBounty { bounty_url },
        }
    }
}

pub fn parse_eth_to_wei(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let (w, f) = raw.split_once('.').unwrap_or((raw, ""));
    let bad =
        w.is_empty() || f.len() > 18 || !w.bytes().chain(f.bytes()).all(|b| b.is_ascii_digit());
    if bad {
        return Err("Enter ETH as a positive decimal with up to 18 fractional digits.".into());
    }
    format!("{w}{f:0<18}")
        .parse::<u128>()
        .ok()
        .filter(|x| *x > 0)
        .map(|x| x.to_string())
        .ok_or_else(|| "Enter a positive ETH amount within range.".into())
}

pub fn private_terms(dir: &Path) -> Vec<String> {
    read_bounded_regular_file_if_present(&dir.join("config.json"), 2 << 20, "config.json")
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| js(&v, "privateWords"))
        .map(|s| PrivacyShieldPolicy::parse_private_terms(&s))
        .unwrap_or_default()
}

pub fn build_poidh_rpc_policy(
    profile: SecurityProfile,
    offline: bool,
    is_online: bool,
    tor_available: bool,
    prefer_tor: bool,
    proxy: Option<String>,
) -> Result<PoidhRpcPolicy, String> {
    let eg = evaluate_poidh_egress(profile, offline, prefer_tor, proxy.as_deref());
    let tor_bad = prefer_tor && (!tor_available || !eg.use_tor || proxy.is_none());
    if !is_online || !eg.allowed || tor_bad {
        let def = "Check the POIDH connection and unlock Cloak.";
        return Err(eg.reason.unwrap_or_else(|| def.into()));
    }
    Ok(PoidhRpcPolicy {
        profile,
        offline,
        prefer_tor,
        tor_socks_proxy: proxy,
        rpc_url_override: None,
        allow_loopback_rpc_for_test: false,
    })
}

pub fn route_lbl(tor: bool) -> &'static str {
    if tor { "Tor" } else { "Direct HTTPS" }
}

pub fn ts(unix: u64) -> String {
    i64::try_from(unix)
        .ok()
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map_or_else(|| unix.to_string(), |t| t.to_rfc3339())
}

pub fn format_bounty_listing(b: &PoidhFeedItem, status_label: &str) -> String {
    let usd = b
        .price_usd
        .filter(|p| p.is_finite() && *p >= 0.0)
        .map(|p| format!(" · USD {p:.2}"))
        .unwrap_or_default();
    let kind = if b.is_multiplayer {
        "Multiplayer"
    } else {
        "Solo"
    };
    let clm = if b.has_claims {
        "Has claims"
    } else {
        "No claims"
    };
    format!(
        "{} #{} · {}\n{}{usd}\n{kind} · {status_label} · {clm}\nIssuer {}\n{}",
        b.network.display_name(),
        b.id,
        b.title,
        b.amount_eth,
        b.issuer,
        b.description
    )
}

pub async fn execute_prepared_poidh_summary(
    dir: &Path,
    op_id: &str,
    reviewed_intent_hash: &str,
    policy: &PoidhRpcPolicy,
) -> Result<String, String> {
    let req = PoidhExecuteTxRequest {
        data_dir: dir,
        op_id,
        reviewed_intent_hash,
        human_approved: true,
        policy,
    };
    let out = execute_prepared_poidh_tx(&req)
        .await
        .map_err(|e| e.to_string())?;
    let h = out.tx_hash.as_deref().unwrap_or("No transaction hash");
    let msg = format!("{:?} · {h}", out.status);
    match out.status {
        PoidhOpStatus::FailedPreSend | PoidhOpStatus::Reverted => Err(msg),
        _ => Ok(msg),
    }
}
