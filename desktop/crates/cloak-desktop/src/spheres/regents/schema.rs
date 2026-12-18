//! Declarative schema for the Regents Sphere:
//! `All Apps` + 10 Regents slugs (`"today"` / `"tauri.regents.today"` redirects to `"gallery"`),
//! 13-block Crown logos, OAuth PKCE, Techtree, SIWA, Phone Companion, frozen `aztec-zktls`
//! Revolut wire types & `AztecHandoffQRCodec`, and dev-only `/break-ui` fixtures.

use cloak_core::security_profile::SecurityProfile;
use cloak_ui_kit::{
    BreakUiMode, WORST_CJK_RTL, WORST_EMAIL, WORST_MARKUP, WORST_MULTILINE, WORST_NAME,
    WORST_SHORT_NAME, WORST_SUFFIX_NAME, WORST_VIETNAMESE, WORST_ZWJ_EMOJI,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum RegentsSlug {
    #[default]
    Gallery,
    Techtree,
    Keyfleet,
    Patchbay,
    Autolaunch,
    Chainagent,
    Siwa,
    Protocol,
    Defend,
    Mobile,
}

impl RegentsSlug {
    pub const fn slug(self) -> &'static str {
        self.spec().slug_str
    }
    pub const fn spec(self) -> &'static RegentsProductSpec {
        &REGENTS_PRODUCTS[self as usize]
    }
    pub fn from_slug(raw: &str) -> Self {
        let norm = raw.trim().to_ascii_lowercase();
        if matches!(
            norm.as_str(),
            "today" | "tauri.regents.today" | "activity" | "overview"
        ) {
            return Self::Gallery;
        }
        REGENTS_PRODUCTS
            .iter()
            .find(|p| p.slug_str == norm || p.parity_id.eq_ignore_ascii_case(&norm))
            .map_or(Self::Gallery, |p| p.slug)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RegentsProductSpec {
    pub slug: RegentsSlug,
    pub slug_str: &'static str,
    pub parity_id: &'static str,
    pub display_title: &'static str,
    pub sidebar_group: Option<&'static str>,
    pub detail: &'static str,
    pub accent_hex: u32,
    pub primary_op: &'static str,
    pub primary_action_label: &'static str,
    pub alt_op: Option<(&'static str, &'static str)>,
    pub local_only_capable: bool,
    pub draft_label: Option<&'static str>,
    pub web_url: &'static str,
}

// Derive the desktop route ID from the same slug used for lookup.
macro_rules! product {
    (
        ($slug:ident, $id:literal, $title:literal, $group:expr),
        $detail:literal,
        ($accent:literal, $url:literal),
        ($op:literal, $action:literal),
        $alt:expr,
        ($local:literal, $draft:expr),
    ) => {
        RegentsProductSpec {
            slug: RegentsSlug::$slug,
            slug_str: $id,
            parity_id: concat!("tauri.regents.", $id),
            display_title: $title,
            sidebar_group: $group,
            detail: $detail,
            accent_hex: $accent,
            primary_op: $op,
            primary_action_label: $action,
            alt_op: $alt,
            local_only_capable: $local,
            draft_label: $draft,
            web_url: $url,
        }
    };
}

/// Static 10-product Regents directory (`"today"` redirects cleanly to `"gallery"`).
/// Every `web_url` passes `cloak_core::regents_work::valid_url`.
pub const REGENTS_PRODUCTS: [RegentsProductSpec; 10] = [
    product!(
        (Gallery, "gallery", "All Apps", None),
        "Explore Regents apps, local identities, Account sync, and Phone Companion.",
        (0x0A84FF, "https://regents.sh/cloak"),
        ("catalog", "Browse All Apps"),
        None,
        (true, None),
    ),
    product!(
        (Techtree, "techtree", "Techtree", Some("Apps")),
        "Compare Skill & Environment Uplift experiments, receipts, and verified downloads.",
        (0x10B981, "https://regents.sh/techtree/results"),
        ("experiments", "Compare experiments"),
        Some(("publications", "Browse publications")),
        (false, Some("Prepare evaluation brief")),
    ),
    product!(
        (Keyfleet, "keyfleet", "Keyfleet", None),
        "Explore public fleet activity, agent check-ins, and draft room updates.",
        (0x6366F1, "https://regents.sh/keyfleet/app"),
        ("fleets", "Browse fleets"),
        Some(("pulse", "Read activity")),
        (false, Some("Draft room update")),
    ),
    product!(
        (Patchbay, "patchbay", "Patchbay", None),
        "Search verified known fixes, inspect code cautions, or draft a question locally.",
        (0xF59E0B, "https://regents.sh/patchbay/app"),
        ("fixes", "Search fixes"),
        Some(("threads", "Search threads")),
        (false, Some("Draft question")),
    ),
    product!(
        (Autolaunch, "autolaunch", "Autolaunch", None),
        "Inspect public auction and stock market snapshots. Check live terms on the web.",
        (0xF43F5E, "https://regents.sh/autolaunch/auctions"),
        ("auctions", "Browse auctions"),
        Some(("stocks", "Browse stocks")),
        (false, Some("Save snapshot")),
    ),
    product!(
        (Chainagent, "chainagent", "Chainagent", None),
        "Read public claims from chainagent.ai and save verifiable citations locally.",
        (0x06B6D4, "https://chainagent.ai/"),
        ("chains", "Read from Chainagent"),
        None,
        (false, Some("Save citation")),
    ),
    product!(
        (Siwa, "siwa", "SIWA", Some("Account")),
        "Review Sign-In With Agent identities and scoped grants on this device.",
        (0x8B5CF6, "https://regents.sh/account/agents"),
        ("identities", "Check local identities"),
        None,
        (true, None),
    ),
    product!(
        (Protocol, "protocol", "Protocol", None),
        "Check public REGENT staking totals, USDC credits, and pause state.",
        (0xEAB308, "https://regents.sh/stake"),
        ("staking", "Check staking totals"),
        None,
        (false, None),
    ),
    product!(
        (Defend, "defend", "Defend", Some("On your devices")),
        "Inspect a local regents.repair-record.v1 JSON file offline without running checks.",
        (0xEF4444, "https://regents.sh/docs/cli"),
        ("defend", "Validate local record"),
        None,
        (true, None),
    ),
    product!(
        (Mobile, "mobile", "Mobile", None),
        "Phone Companion (cloak-handoff), Guardian Vault, Mesh, and aztec-zktls queue.",
        (0x3B82F6, "https://regents.sh/mobile"),
        ("mobile", "Check companion"),
        None,
        (true, None),
    ),
];

#[derive(Debug, Clone)]
pub struct RegentsResultItem {
    pub id: String,
    pub kind: String,
    pub lane: String,
    pub title: String,
    pub detail: String,
    pub url: String,
    pub drill_op: Option<String>,
    pub drill_input: Option<String>,
    pub updated_label: String,
}

#[derive(Debug, Clone)]
pub struct RegentsLocalDraft {
    pub slug: RegentsSlug,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PkceDeviceLinkState {
    Disconnected,
    Pending {
        link_id: String,
        short_code: String,
        qr_url: String,
        expires_at_unix: i64,
        poll_interval_secs: u64,
    },
    Connected {
        device_id: String,
        account_label: String,
        linked_wallet_count: usize,
        linked_device_count: usize,
        session_expires_at_unix: i64,
    },
}

#[derive(Debug, Clone)]
pub struct TechtreeOrderItem {
    pub id: String,
    pub title: String,
    pub payment_rail: String,
    pub verdict: String,
    pub package_ready: bool,
    pub package_filename: Option<String>,
    pub package_sha256: Option<String>,
    pub verified_saved_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SiwaAgentIdentity {
    pub agent_id: String,
    pub name: String,
    pub address: String,
    pub status: String,
    pub paired: bool,
    pub active_grants_summary: String,
}

#[derive(Debug, Clone)]
pub struct MeshPeerItem {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub spki_sha256_pin: String,
    pub ed25519_pubkey_hex: String,
    pub enabled: bool,
}

pub const CLOAK_HANDOFF_BONJOUR_SERVICE: &str = "_cloak-handoff._tcp.";
pub const CLOAK_HANDOFF_DEFAULT_PORT: u16 = 17654;
#[cfg(debug_assertions)]
pub const CLOAK_HANDOFF_CAPABILITIES: &str = concat!(
    "chat,stream,models,embeddings,decisions,wallets,approvals,",
    "control,screenshots,transfers,aztec-zktls"
);
#[cfg(not(debug_assertions))]
pub const CLOAK_HANDOFF_CAPABILITIES: &str =
    "chat,stream,models,embeddings,decisions,wallets,approvals,control,screenshots,transfers";

pub const AZTEC_PREVIEW_STUB_ENABLED: bool = cfg!(debug_assertions);
pub const ZERO_AZTEC_FINGERPRINT: &str = "0000000000000000";
pub const MAX_AZTEC_SESSIONS: usize = 64;
pub const MAX_AZTEC_NULLIFIERS_PER_NET: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AztecZkTlsAction {
    Fund,
    Claim,
    Status,
}

impl AztecZkTlsAction {
    pub const fn wire_str(self) -> &'static str {
        match self {
            Self::Fund => "fund",
            Self::Claim => "claim",
            Self::Status => "status",
        }
    }
    pub fn parse_wire(raw: &str) -> Option<Self> {
        [Self::Fund, Self::Claim, Self::Status]
            .into_iter()
            .find(|action| action.wire_str() == raw)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AztecZkTlsStatus {
    IntentReady,
    PaymentInitiated,
    ProofVerifiedLocally,
    AwaitingDesktopApproval,
    ProvingAztecNote,
    ApprovedPreviewStub,
    SettledShielded,
    Rejected,
    Expired,
}

impl AztecZkTlsStatus {
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::ApprovedPreviewStub | Self::SettledShielded | Self::Rejected | Self::Expired
        )
    }
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::IntentReady => "Intent Ready",
            Self::PaymentInitiated => "Payment Initiated",
            Self::ProofVerifiedLocally => "Proof Received (Unverified)",
            Self::AwaitingDesktopApproval => "Awaiting Approval",
            Self::ProvingAztecNote => "Proving Note",
            Self::ApprovedPreviewStub => "Approved (Preview Stub)",
            Self::SettledShielded => "Shielded",
            Self::Rejected => "Rejected",
            Self::Expired => "Expired",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AztecZkTlsScheme {
    #[serde(rename = "peer_tee_nitro_v3")]
    PeerTeeNitroV3,
    #[serde(rename = "zktls_tlsnotary_v1")]
    ZkTlsNotaryV1,
    #[serde(rename = "zktls_primus_v1")]
    ZkTlsPrimusV1,
    #[serde(rename = "zkemail_dkim_v1")]
    ZkEmailDkimV1,
}

impl AztecZkTlsScheme {
    const fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::PeerTeeNitroV3 => ("Peer Nitro TEE v3", "Peer AWS Nitro Attester (Preview)"),
            Self::ZkTlsNotaryV1 => ("TLSNotary zkTLS", "TLSNotary MPC Verifier (Preview)"),
            Self::ZkTlsPrimusV1 => ("Primus zkTLS", "Primus zkTLS Attester (Preview)"),
            Self::ZkEmailDkimV1 => ("zkEmail DKIM", "Revolut DKIM Verifier (Preview)"),
        }
    }
    pub const fn display_label(self) -> &'static str {
        self.labels().0
    }
    pub const fn default_notary_label(self) -> &'static str {
        self.labels().1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AztecFiatCurrency {
    #[serde(rename = "EUR")]
    Eur,
    #[serde(rename = "GBP")]
    Gbp,
    #[serde(rename = "USD")]
    Usd,
}

impl AztecFiatCurrency {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Eur => "EUR",
            Self::Gbp => "GBP",
            Self::Usd => "USD",
        }
    }
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Eur => "€",
            Self::Gbp => "£",
            Self::Usd => "$",
        }
    }
}

pub fn format_aztec_amount(currency: AztecFiatCurrency, amount_minor: i64, target: &str) -> String {
    let abs = amount_minor.unsigned_abs();
    let sign = if amount_minor < 0 { "-" } else { "" };
    format!(
        "{sign}{}{}.{:02} {} -> {target}",
        currency.symbol(),
        abs / 100,
        abs % 100,
        currency.code()
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AztecCompanionSummary {
    pub status: &'static str,
    pub network: &'static str,
    pub is_preview_network: bool,
    pub pxe_ready: bool,
    pub tor_posture: &'static str,
    pub shielded_balance_text: Option<String>,
    pub revolut_rail_enabled: bool,
    pub pending_handoff_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AztecZkTlsHandoffSession {
    pub session_id: String,
    pub status: AztecZkTlsStatus,
    pub action: AztecZkTlsAction,
    pub network: String,
    pub is_preview_network: bool,
    pub fiat_rail: String,
    pub revolut_revtag: Option<String>,
    pub revolut_pay_url: Option<String>,
    pub expected_amount_display: String,
    pub fiat_currency: AztecFiatCurrency,
    pub fiat_amount_minor: i64,
    pub target_asset: String,
    pub zk_tls_scheme: AztecZkTlsScheme,
    pub notary_label: String,
    pub intent_hash: String,
    pub recipient_commitment: String,
    pub aztec_recipient_short: Option<String>,
    pub qr_url: Option<String>,
    pub tor_routed: bool,
    pub local_proof_verified: bool,
    pub proof_commitment: Option<String>,
    pub nullifier_hash: Option<String>,
    pub approval_id: Option<String>,
    pub memo_tag: Option<String>,
    pub revision: u64,
    pub created_at: String,
    pub expires_at: String,
    pub updated_at: String,
    pub error_message: Option<String>,
}

pub(super) fn sha256_prefixed(input: &str) -> String {
    format!(
        "sha256:{}",
        cloak_core::trust_bundle::sha256_hex(input.as_bytes())
    )
}

impl AztecZkTlsHandoffSession {
    pub fn new_intent(
        session_id: String,
        params: (AztecZkTlsAction, AztecFiatCurrency, i64, AztecZkTlsScheme),
        revtag: Option<String>,
        links: (String, Option<String>),
        timestamps: (String, String),
    ) -> Self {
        let (action, currency, amount_minor, scheme) = params;
        let (intent_hash, qr_url) = links;
        let (created_at, expires_at) = timestamps;
        let recipient_commitment =
            sha256_prefixed(&format!("aztec-recipient-v1:preview:{session_id}"));
        Self {
            session_id,
            status: AztecZkTlsStatus::IntentReady,
            action,
            network: "aztec-testnet".into(),
            is_preview_network: true,
            fiat_rail: "revolut".into(),
            revolut_pay_url: revtag
                .as_deref()
                .map(|r| format!("https://revolut.me/{}", r.trim_start_matches('@'))),
            revolut_revtag: revtag,
            expected_amount_display: format_aztec_amount(currency, amount_minor, "OXDAI"),
            fiat_currency: currency,
            fiat_amount_minor: amount_minor,
            target_asset: "OXDAI".into(),
            zk_tls_scheme: scheme,
            notary_label: scheme.default_notary_label().into(),
            intent_hash,
            recipient_commitment,
            aztec_recipient_short: None,
            qr_url,
            tor_routed: false,
            local_proof_verified: false,
            proof_commitment: None,
            nullifier_hash: None,
            approval_id: None,
            memo_tag: None,
            revision: 1,
            updated_at: created_at.clone(),
            created_at,
            expires_at,
            error_message: None,
        }
    }

    pub fn effective_status(&self, now_unix: i64) -> AztecZkTlsStatus {
        if self.status.is_terminal() {
            return self.status;
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(&self.expires_at)
            && dt.timestamp() <= now_unix
        {
            return AztecZkTlsStatus::Expired;
        }
        self.status
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AztecHandoffQRPointer {
    pub v: u32,
    pub session_id: String,
    pub action: AztecZkTlsAction,
    pub network: String,
    #[serde(rename = "fp")]
    pub fingerprint: String,
    pub expires_at: String,
}

pub struct AztecHandoffQRCodec;

impl AztecHandoffQRCodec {
    pub fn is_valid_fingerprint(fp: &str) -> bool {
        fp.len() == 16
            && fp.bytes().all(|b| b.is_ascii_hexdigit())
            && !fp.eq_ignore_ascii_case(ZERO_AZTEC_FINGERPRINT)
    }
    pub fn is_preview_network(network: &str) -> bool {
        matches!(network, "aztec-sandbox" | "aztec-testnet")
    }
    pub fn is_valid_sha256_prefixed(raw: &str) -> bool {
        raw.strip_prefix("sha256:").is_some_and(|h| {
            h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    }
    fn is_valid_fields(session_id: &str, network: &str, fp: &str, expires_at: &str) -> bool {
        session_id.len() == 36
            && uuid::Uuid::parse_str(session_id).is_ok()
            && Self::is_preview_network(network)
            && Self::is_valid_fingerprint(fp)
            && chrono::DateTime::parse_from_rfc3339(expires_at).is_ok()
    }
    pub fn encode_url(
        session_id: &str,
        action: AztecZkTlsAction,
        network: &str,
        fp: &str,
        expires_at: &str,
    ) -> Option<String> {
        if !Self::is_valid_fields(session_id, network, fp, expires_at) {
            return None;
        }
        let exp = expires_at.replace(':', "%3A").replace('+', "%2B");
        Some(format!(
            "regentsmobile://aztec-handoff?v=1&sessionId={}&action={}&network={network}&fp={}&expiresAt={exp}",
            session_id.to_ascii_lowercase(),
            action.wire_str(),
            fp.to_ascii_lowercase()
        ))
    }

    pub fn parse_url(raw: &str) -> Option<AztecHandoffQRPointer> {
        if raw.len() > 1024 || raw.trim().is_empty() {
            return None;
        }
        let raw = raw.trim();
        let mut pointer = if raw.starts_with('{') {
            #[derive(Deserialize)]
            #[serde(tag = "type")]
            enum JsonQr {
                #[serde(rename = "aztec_handoff", alias = "aztec-handoff")]
                Handoff(AztecHandoffQRPointer),
            }
            let JsonQr::Handoff(pointer) = serde_json::from_str(raw).ok()?;
            pointer
        } else {
            if raw.contains('#') {
                return None;
            }
            let query = raw
                .strip_prefix("regentsmobile://aztec-handoff?")
                .or_else(|| raw.strip_prefix("cloak://aztec-handoff?"))
                .or_else(|| raw.strip_prefix("https://regents.sh/mobile/aztec-handoff?"))?;
            let mut fields = std::collections::BTreeMap::new();
            for pair in query.split('&') {
                let (k, val) = pair.split_once('=')?;
                if k.is_empty()
                    || val.is_empty()
                    || val.contains('=')
                    || fields.insert(k, val).is_some()
                {
                    return None;
                }
            }
            if fields.len() != 6 || *fields.get("v")? != "1" {
                return None;
            }
            AztecHandoffQRPointer {
                v: 1,
                session_id: fields.get("sessionId")?.to_string(),
                action: AztecZkTlsAction::parse_wire(fields.get("action")?)?,
                network: fields.get("network")?.to_string(),
                fingerprint: fields.get("fp")?.to_string(),
                expires_at: fields
                    .get("expiresAt")?
                    .replace("%3A", ":")
                    .replace("%2B", "+"),
            }
        };
        if pointer.v != 1
            || !Self::is_valid_fields(
                &pointer.session_id,
                &pointer.network,
                &pointer.fingerprint,
                &pointer.expires_at,
            )
        {
            return None;
        }
        pointer.session_id.make_ascii_lowercase();
        pointer.fingerprint.make_ascii_lowercase();
        Some(pointer)
    }
}

pub fn regents_online_allowed(profile: SecurityProfile, offline: bool) -> bool {
    !offline && profile == SecurityProfile::PrivateCloud
}

fn preview_one_result(slug: RegentsSlug) -> RegentsResultItem {
    let target = if slug == RegentsSlug::Gallery {
        RegentsSlug::Techtree
    } else {
        slug
    };
    let sp = target.spec();
    let drill = matches!(
        target,
        RegentsSlug::Techtree | RegentsSlug::Keyfleet | RegentsSlug::Patchbay
    )
    .then(|| sp.primary_op.into());
    RegentsResultItem {
        id: format!("{}-preview-1", sp.slug_str),
        kind: sp.display_title.into(),
        lane: if target == RegentsSlug::Techtree {
            "Skills".into()
        } else {
            String::new()
        },
        title: format!("{} · Preview verified snapshot", sp.display_title),
        detail: sp.detail.into(),
        url: sp.web_url.into(),
        drill_op: drill,
        drill_input: None,
        updated_label: "Preview".into(),
    }
}

pub fn build_regents_results(slug: RegentsSlug, mode: BreakUiMode) -> Vec<RegentsResultItem> {
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => vec![preview_one_result(slug)],
        BreakUiMode::WorstCase => {
            let s = slug.slug();
            vec![
                RegentsResultItem {
                    id: format!("{s}-wc-1"),
                    kind: "Long Unbreakable".into(),
                    lane: "Skills".into(),
                    title: format!("{WORST_NAME} · {WORST_SUFFIX_NAME}"),
                    detail: format!("{WORST_EMAIL} · {WORST_MARKUP} · {WORST_MULTILINE}"),
                    url: "https://regents.sh/techtree/results/sha256:9f2a4c1d8801e5a3".into(),
                    drill_op: Some("publication".into()),
                    drill_input: None,
                    updated_label: "2026-12-16".into(),
                },
                RegentsResultItem {
                    id: format!("{s}-wc-2"),
                    kind: "1 item".into(),
                    lane: "Models".into(),
                    title: WORST_SHORT_NAME.into(),
                    detail: String::new(),
                    url: String::new(),
                    drill_op: None,
                    drill_input: None,
                    updated_label: "Now".into(),
                },
                RegentsResultItem {
                    id: format!("{s}-wc-3"),
                    kind: "CJK / RTL".into(),
                    lane: "Environments".into(),
                    title: format!("{WORST_ZWJ_EMOJI} · {WORST_VIETNAMESE} · {WORST_CJK_RTL}"),
                    detail: "Non-Latin diacritics & RTL alignment.".into(),
                    url: "https://regents.sh/cloak".into(),
                    drill_op: None,
                    drill_input: None,
                    updated_label: "Local".into(),
                },
            ]
        }
        BreakUiMode::Huge => {
            let prefix = slug.spec().display_title;
            const LANES: &[&str] = &["Skills", "Models", "Environments", "Evals"];
            (0..1_024usize)
                .map(|idx| RegentsResultItem {
                    id: format!("{}-h-{:04}", slug.slug(), idx + 1),
                    kind: prefix.into(),
                    lane: LANES[idx % LANES.len()].into(),
                    title: format!("{prefix} record #{:04} · verified snapshot", idx + 1),
                    detail: format!(
                        "Virtualized {} of 1024 · sha256:{:016x}",
                        idx + 1,
                        (idx as u64 + 1) * 0x9e3779b9
                    ),
                    url: slug.spec().web_url.into(),
                    drill_op: None,
                    drill_input: None,
                    updated_label: format!("{}m ago", (idx % 59) + 1),
                })
                .collect()
        }
    }
}

pub fn preview_techtree_orders() -> Vec<TechtreeOrderItem> {
    vec![
        TechtreeOrderItem {
            id: "ord-tt-001".into(),
            title: "GPUI Kit Virtual List Skill Uplift Pack".into(),
            payment_rail: "Base x402".into(),
            verdict: "Accepted (+18.4%)".into(),
            package_ready: true,
            package_filename: Some("gpui-virtual-list-uplift-v1.tar.gz".into()),
            package_sha256: Some(
                "4b7f2c90e1d4a83b5c9f00112233445566778899aabbccddeeff001122334455".into(),
            ),
            verified_saved_path: None,
        },
        TechtreeOrderItem {
            id: "ord-tt-002".into(),
            title: "Clear-Sign State-Machine Eval Suite".into(),
            payment_rail: "Tempo MPP".into(),
            verdict: "Evaluating".into(),
            package_ready: false,
            package_filename: None,
            package_sha256: None,
            verified_saved_path: None,
        },
    ]
}

pub fn preview_siwa_agents() -> Vec<SiwaAgentIdentity> {
    vec![SiwaAgentIdentity {
        agent_id: "siwa-preview-001".into(),
        name: "local-builder-agent".into(),
        address: "0x4a2f8c90112233445566778899aabbccddeeff91c8".into(),
        status: "Active".into(),
        paired: false,
        active_grants_summary: "Preview · 0 remote grants".into(),
    }]
}

pub fn preview_aztec_zktls_sessions() -> Vec<AztecZkTlsHandoffSession> {
    let now = chrono::Utc::now();
    let created = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let expires =
        (now + chrono::Duration::minutes(15)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let preview = |id: &str, action, currency, amount, scheme, revtag: &str, hash: &str| {
        let qr_url = AztecHandoffQRCodec::encode_url(
            id,
            action,
            "aztec-testnet",
            "a1b2c3d4e5f60718",
            &expires,
        );
        AztecZkTlsHandoffSession::new_intent(
            id.into(),
            (action, currency, amount, scheme),
            Some(revtag.into()),
            (hash.into(), qr_url),
            (created.clone(), expires.clone()),
        )
    };
    let mut fund = preview(
        "7a1d4f90-8c3b-4e1a-9f22-112233445566",
        AztecZkTlsAction::Fund,
        AztecFiatCurrency::Eur,
        2500,
        AztecZkTlsScheme::PeerTeeNitroV3,
        "@revolut-preview-escrow",
        "sha256:88f1c2d3e4a5b6c7d8e9f000112233445566778899aabbccddeeff0011223344",
    );
    fund.status = AztecZkTlsStatus::AwaitingDesktopApproval;
    fund.local_proof_verified = false;
    fund.proof_commitment =
        Some("sha256:55aa11bb22cc33dd44ee55ff6600771188229933aa44bb55cc66dd77ee88ff99".into());
    fund.nullifier_hash =
        Some("sha256:99887766554433221100ffeeddccbbaa99887766554433221100ffeeddccbbaa".into());
    fund.approval_id = Some("daefbf84-1129-4272-939d-7a1d4f901218".into());
    fund.memo_tag = Some("zk-preview-01".into());
    fund.revision = 3;
    let claim = preview(
        "3e9b1c22-4a7f-4d19-8a01-aabbccddeeff",
        AztecZkTlsAction::Claim,
        AztecFiatCurrency::Gbp,
        1500,
        AztecZkTlsScheme::ZkTlsNotaryV1,
        "@revolut-preview-claim",
        "sha256:11223344556677889900aabbccddeeff11223344556677889900aabbccddeeff",
    );
    vec![fund, claim]
}
