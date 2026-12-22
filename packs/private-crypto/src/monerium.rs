//! Pure Monerium API v2 formatting, local validation, and probe status adapters.

use chrono::{DateTime, Utc};
use cloak_core::monerium::{
    MoneriumAccountKind, MoneriumBalance, MoneriumEnvironment, MoneriumOrderIntent,
    MoneriumRecipientKind, MoneriumSessionStatus, build_counterpart_details_json, format_eur_cents,
    parse_eur_to_cents, validate_and_normalize_iban,
};
use cloak_pack_sdk::path_safety::middle_truncate;
use cloak_pack_sdk::view_model::ViewTone;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoneriumProbeConnection {
    ConnectedSynced,
    ConnectedAwaitingSync,
    StagedDisconnected,
    NotConnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderFormValidation {
    pub can_prepare: bool,
    pub hint: String,
}

pub fn select_probe_environment(
    sandbox_connected: bool,
    prod_connected: bool,
    sandbox_cid_present: bool,
    prod_cid_present: bool,
) -> MoneriumEnvironment {
    if prod_connected {
        MoneriumEnvironment::Production
    } else if sandbox_connected || !prod_cid_present || sandbox_cid_present {
        MoneriumEnvironment::Sandbox
    } else {
        MoneriumEnvironment::Production
    }
}

pub fn total_eure_cents(balances: &[MoneriumBalance]) -> u64 {
    balances
        .iter()
        .fold(0u64, |acc, b| acc.saturating_add(b.amount_cents))
}

pub fn format_eur_input(cents: u64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

pub fn classify_probe_status(
    env: MoneriumEnvironment,
    session: &MoneriumSessionStatus,
    use_tor: bool,
    tor_ready: bool,
    iban_count: usize,
    total_cents: u64,
) -> (MoneriumProbeConnection, String, Option<String>) {
    let balance_summary = (session.connected || total_cents > 0)
        .then(|| format!("{} EURe", format_eur_cents(total_cents)));
    let dn = env.display_name();
    let transport_ready = !use_tor || tor_ready;
    let (conn, detail) = if session.connected && transport_ready {
        let route = if use_tor {
            "Private Funds Tor ready"
        } else {
            "Direct HTTPS"
        };
        (
            MoneriumProbeConnection::ConnectedSynced,
            format!("Connected ({dn}) · {iban_count} IBAN(s) · {route}."),
        )
    } else if session.connected {
        (
            MoneriumProbeConnection::ConnectedAwaitingSync,
            format!("Connected ({dn}) · Start Private Funds Tor to sync or submit SEPA orders."),
        )
    } else if session.has_pending_oauth {
        (
            MoneriumProbeConnection::StagedDisconnected,
            format!("OAuth PKCE sign-in pending ({dn}) · Finish callback in browser."),
        )
    } else if !session.client_id.trim().is_empty() {
        (
            MoneriumProbeConnection::StagedDisconnected,
            format!("{dn} OAuth client_id ready · Sign in to connect IBAN & EURe."),
        )
    } else {
        (
            MoneriumProbeConnection::NotConnected,
            "Configure your Monerium OAuth client_id to connect SEPA Instant <-> EURe.".into(),
        )
    };
    (conn, detail, balance_summary)
}

pub fn is_intent_approval_current(
    intent: &MoneriumOrderIntent,
    policy_epoch: u64,
    now: DateTime<Utc>,
) -> bool {
    intent.approval_binding.policy_epoch == policy_epoch && intent.can_submit_at(now)
}

pub fn active_wallet_matches_draft(active_wallet: Option<&str>, source_addr_draft: &str) -> bool {
    active_wallet
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|addr| {
            let draft = source_addr_draft.trim();
            draft.is_empty() || draft.eq_ignore_ascii_case(addr)
        })
}

pub fn posture_banner(
    transport_ok: bool,
    use_tor: bool,
    fallback_detail: &str,
) -> (ViewTone, &'static str, String) {
    if !transport_ok {
        let title = if use_tor {
            "Private Funds Tor & Normal Web Boundary"
        } else {
            "Normal Web Boundary"
        };
        (ViewTone::SecurityOrange, title, fallback_detail.to_owned())
    } else if use_tor {
        let body = "Traffic routes over Private Funds Tor (socks5h://). Monerium links a \
                    regulated SEPA IBAN to your chosen address — keep it separate from shielded pools.";
        (
            ViewTone::InfoBlue,
            "Monerium KYC-Linked IBAN Privacy Boundary",
            body.into(),
        )
    } else {
        let body = "Monerium is using Direct HTTPS (exposes your IP to Monerium; shielded pools \
                    remain Tor-only). Keep this KYC IBAN separate from shielded addresses.";
        (
            ViewTone::SecurityOrange,
            "Monerium Direct HTTPS & KYC Privacy Boundary",
            body.into(),
        )
    }
}

pub fn session_badge_label(
    connected: bool,
    callback_ready: bool,
    loopback_listening: bool,
    env: MoneriumEnvironment,
) -> String {
    match (connected, callback_ready, loopback_listening) {
        (true, _, _) => format!("Connected ({})", env.display_name()),
        (_, true, _) => "Callback ready".into(),
        (_, _, true) => "Waiting for browser…".into(),
        _ => "Disconnected".into(),
    }
}

pub fn client_id_source_note(source: Option<&str>) -> &'static str {
    match source {
        Some("bundled") => "Built-in Cloak Client ID ready",
        Some("env") => "Environment Client ID ready",
        Some("custom") => "Custom Client ID saved",
        _ => "Paste your Monerium OAuth Client ID (or set CLOAK_MONERIUM_*_CLIENT_ID)",
    }
}

pub fn profile_subtitle(
    connected_session: Option<&MoneriumSessionStatus>,
    client_id_source: Option<&str>,
    redirect_uri: &str,
) -> String {
    let cid_note = client_id_source_note(client_id_source);
    match connected_session {
        Some(ss) => {
            let who = ss
                .email
                .as_deref()
                .or(ss.default_profile.as_deref())
                .unwrap_or("connected");
            let state = ss.profile_state.as_deref().unwrap_or("active");
            format!("Profile {who} ({state}) · {cid_note}")
        }
        None => format!("{cid_note} · Callback {redirect_uri}"),
    }
}

pub fn wallet_link_subtitle(
    account_kind: MoneriumAccountKind,
    active_addr: Option<&str>,
    eoa_one_click: bool,
) -> String {
    if eoa_one_click {
        let short = middle_truncate(active_addr.unwrap_or(""), 14);
        format!(
            "Cloak Wallet {short} ready for 1-click ownership signing (owner confirmation required)."
        )
    } else if account_kind == MoneriumAccountKind::SafeV141 {
        "Safe v1.4.1 uses EIP-1271 contract signatures. Build the challenge, sign in Safe, then paste.".into()
    } else if let Some(addr) = active_addr {
        let short = middle_truncate(addr, 14);
        format!(
            "Active Cloak Wallet is {short} — match it for 1-click signing, or paste an external signature."
        )
    } else {
        "Open your Cloak EVM wallet for 1-click signing, or build & paste an external signature."
            .into()
    }
}

pub fn validate_order_form_draft(
    recipient_kind: MoneriumRecipientKind,
    recipient_name: &str,
    recipient_country: &str,
    recipient_iban: &str,
    amount_eur: &str,
) -> OrderFormValidation {
    let norm_iban = validate_and_normalize_iban(recipient_iban);
    let amt_ok = parse_eur_to_cents(amount_eur).is_ok();
    let country = (!recipient_country.trim().is_empty()).then_some(recipient_country.trim());
    let details = norm_iban
        .as_ref()
        .ok()
        .map(|ib| build_counterpart_details_json(recipient_kind, recipient_name, country, ib));
    let can_prepare = norm_iban.is_ok() && amt_ok && details.as_ref().is_some_and(Result::is_ok);
    let hint = if !recipient_iban.trim().is_empty() && norm_iban.is_err() {
        "IBAN failed local ISO 13616 MOD-97 check.".to_owned()
    } else if !amount_eur.trim().is_empty() && !amt_ok {
        "Enter a positive EUR decimal with at most 2 decimals (e.g. 125.50).".to_owned()
    } else if !recipient_name.trim().is_empty()
        && let Some(Err(err)) = details
    {
        err.to_string()
    } else {
        "Stage a deterministic ERC-7730 clear-sign preview before signing or submitting.".to_owned()
    };
    OrderFormValidation { can_prepare, hint }
}
