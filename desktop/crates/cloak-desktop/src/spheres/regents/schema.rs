//! Declarative schema for the Regents Sphere:
//! `All Apps` + 10 Regents slugs (`"today"` / `"tauri.regents.today"` redirects to `"gallery"`),
//! OAuth PKCE, Techtree, SIWA, Phone Companion, and dev-only `/break-ui` fixtures.

use cloak_core::security_profile::SecurityProfile;
use cloak_ui_kit::{BreakUiHarness, BreakUiMode};
const WORST_NAME: &str = cloak_ui_kit::BreakUiHarness::WORST_NAME;
const WORST_EMAIL: &str = cloak_ui_kit::BreakUiHarness::WORST_EMAIL;
const WORST_CJK_RTL: &str = cloak_ui_kit::BreakUiHarness::WORST_CJK_RTL;
const WORST_ZWJ_EMOJI: &str = cloak_ui_kit::BreakUiHarness::WORST_ZWJ_EMOJI;
const WORST_VIETNAMESE: &str = cloak_ui_kit::BreakUiHarness::WORST_VIETNAMESE;
const WORST_SUFFIX_NAME: &str = cloak_ui_kit::BreakUiHarness::WORST_SUFFIX_NAME;
const WORST_MARKUP: &str = cloak_ui_kit::BreakUiHarness::WORST_MARKUP;
const WORST_MULTILINE: &str = cloak_ui_kit::BreakUiHarness::WORST_MULTILINE;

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
    pub const ALL: &'static [Self] = &[
        Self::Gallery,
        Self::Techtree,
        Self::Keyfleet,
        Self::Patchbay,
        Self::Autolaunch,
        Self::Chainagent,
        Self::Siwa,
        Self::Protocol,
        Self::Defend,
        Self::Mobile,
    ];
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

macro_rules! product {
    (
        $s:ident, $id:literal, $t:literal, $g:expr, $d:literal, $c:literal,
        $u:literal, $op:literal, $a:literal, $alt:expr, $loc:literal, $dr:expr
    ) => {
        RegentsProductSpec {
            slug: RegentsSlug::$s,
            slug_str: $id,
            parity_id: concat!("tauri.regents.", $id),
            display_title: $t,
            sidebar_group: $g,
            detail: $d,
            accent_hex: $c,
            primary_op: $op,
            primary_action_label: $a,
            alt_op: $alt,
            local_only_capable: $loc,
            draft_label: $dr,
            web_url: $u,
        }
    };
}

/// Static 10-product Regents directory; every `web_url` passes `cloak_core::regents_work::valid_url`.
pub const REGENTS_PRODUCTS: [RegentsProductSpec; 10] = [
    product!(
        Gallery,
        "gallery",
        "All Apps",
        None,
        "Explore Regents apps, local identities, Account sync, and Phone Companion.",
        0x0A84FF,
        "https://regents.sh/cloak",
        "catalog",
        "Browse All Apps",
        None,
        true,
        None
    ),
    product!(
        Techtree,
        "techtree",
        "Techtree",
        Some("Apps"),
        "Compare Skill & Environment Uplift experiments, receipts, and verified downloads.",
        0x10B981,
        "https://regents.sh/techtree/results",
        "experiments",
        "Compare experiments",
        Some(("publications", "Browse publications")),
        false,
        Some("Prepare evaluation brief")
    ),
    product!(
        Keyfleet,
        "keyfleet",
        "Keyfleet",
        None,
        "Explore public fleet activity, agent check-ins, and draft room updates.",
        0x6366F1,
        "https://regents.sh/keyfleet/app",
        "fleets",
        "Browse fleets",
        Some(("pulse", "Read activity")),
        false,
        Some("Draft room update")
    ),
    product!(
        Patchbay,
        "patchbay",
        "Patchbay",
        None,
        "Search verified known fixes, inspect code cautions, or draft a question locally.",
        0xF59E0B,
        "https://regents.sh/patchbay/app",
        "fixes",
        "Search fixes",
        Some(("threads", "Search threads")),
        false,
        Some("Draft question")
    ),
    product!(
        Autolaunch,
        "autolaunch",
        "Autolaunch",
        None,
        "Inspect public auction and stock market snapshots. Check live terms on the web.",
        0xF43F5E,
        "https://regents.sh/autolaunch/auctions",
        "auctions",
        "Browse auctions",
        Some(("stocks", "Browse stocks")),
        false,
        Some("Save snapshot")
    ),
    product!(
        Chainagent,
        "chainagent",
        "Chainagent",
        None,
        "Read public claims from chainagent.ai and save verifiable citations locally.",
        0x06B6D4,
        "https://chainagent.ai/",
        "chains",
        "Read from Chainagent",
        None,
        false,
        Some("Save citation")
    ),
    product!(
        Siwa,
        "siwa",
        "SIWA",
        Some("Account"),
        "Review Sign-In With Agent identities and scoped grants on this device.",
        0x8B5CF6,
        "https://regents.sh/account/agents",
        "identities",
        "Check local identities",
        None,
        true,
        None
    ),
    product!(
        Protocol,
        "protocol",
        "Protocol",
        None,
        "Check public REGENT staking totals, USDC credits, and pause state.",
        0xEAB308,
        "https://regents.sh/stake",
        "staking",
        "Check staking totals",
        None,
        false,
        None
    ),
    product!(
        Defend,
        "defend",
        "Defend",
        Some("On your devices"),
        "Inspect a local regents.repair-record.v1 JSON file offline without running checks.",
        0xEF4444,
        "https://regents.sh/docs/cli",
        "defend",
        "Validate local record",
        None,
        true,
        None
    ),
    product!(
        Mobile,
        "mobile",
        "Mobile",
        None,
        "Phone Companion (cloak-handoff), Guardian Vault, and Mesh peers.",
        0x3B82F6,
        "https://regents.sh/mobile",
        "mobile",
        "Check companion",
        None,
        true,
        None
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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PkceDeviceLinkState {
    #[default]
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
pub const CLOAK_HANDOFF_CAPABILITIES: &str =
    "chat,stream,models,embeddings,decisions,wallets,aztec-zktls,approvals,control,screenshots,transfers";

pub fn regents_online_allowed(profile: SecurityProfile, offline: bool) -> bool {
    !offline && profile == SecurityProfile::PrivateCloud
}

fn item(
    id: String,
    (kind, lane, url, drill_op): (&str, &str, &str, Option<&str>),
    title: String,
    detail: String,
    updated: String,
) -> RegentsResultItem {
    RegentsResultItem {
        id,
        kind: kind.into(),
        lane: lane.into(),
        title,
        detail,
        url: url.into(),
        drill_op: drill_op.map(str::to_owned),
        drill_input: None,
        updated_label: updated,
    }
}

pub fn build_regents_results(slug: RegentsSlug, mode: BreakUiMode) -> Vec<RegentsResultItem> {
    let target = if slug == RegentsSlug::Gallery {
        RegentsSlug::Techtree
    } else {
        slug
    };
    let sp = target.spec();
    let s = slug.slug();
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => {
            let drill = matches!(
                target,
                RegentsSlug::Techtree | RegentsSlug::Keyfleet | RegentsSlug::Patchbay
            )
            .then_some(sp.primary_op);
            let lane = if target == RegentsSlug::Techtree {
                "Skills"
            } else {
                ""
            };
            vec![item(
                format!("{}-preview-1", sp.slug_str),
                (sp.display_title, lane, sp.web_url, drill),
                format!("{} · Preview verified snapshot", sp.display_title),
                sp.detail.into(),
                "Preview".into(),
            )]
        }
        BreakUiMode::WorstCase => vec![
            item(
                format!("{s}-wc-1"),
                (
                    "Long Unbreakable",
                    "Skills",
                    "https://regents.sh/techtree/results/sha256:9f2a4c1d8801e5a3",
                    Some("publication"),
                ),
                format!("{WORST_NAME} · {WORST_SUFFIX_NAME}"),
                format!("{WORST_EMAIL} · {WORST_MARKUP} · {WORST_MULTILINE}"),
                "2026-12-16".into(),
            ),
            item(
                format!("{s}-wc-2"),
                ("1 item", "Models", "", None),
                BreakUiHarness::WORST_SHORT_NAME.into(),
                String::new(),
                "Now".into(),
            ),
            item(
                format!("{s}-wc-3"),
                (
                    "CJK / RTL",
                    "Environments",
                    "https://regents.sh/cloak",
                    None,
                ),
                format!("{WORST_ZWJ_EMOJI} · {WORST_VIETNAMESE} · {WORST_CJK_RTL}"),
                "Non-Latin diacritics & RTL alignment.".into(),
                "Local".into(),
            ),
        ],
        BreakUiMode::Huge => {
            const LANES: &[&str] = &["Skills", "Models", "Environments", "Evals"];
            let pfx = slug.spec().display_title;
            (0..1_024usize)
                .map(|i| {
                    item(
                        format!("{s}-h-{:04}", i + 1),
                        (pfx, LANES[i % LANES.len()], slug.spec().web_url, None),
                        format!("{pfx} record #{:04} · verified snapshot", i + 1),
                        format!(
                            "Virtualized {} of 1024 · sha256:{:016x}",
                            i + 1,
                            (i as u64 + 1) * 0x9e3779b9
                        ),
                        format!("{}m ago", (i % 59) + 1),
                    )
                })
                .collect()
        }
    }
}

pub fn preview_techtree_orders() -> Vec<TechtreeOrderItem> {
    const SHA: &str = "4b7f2c90e1d4a83b5c9f00112233445566778899aabbccddeeff001122334455";
    [
        (
            "ord-tt-001",
            "GPUI Kit Virtual List Skill Uplift Pack",
            "Base x402",
            "Accepted (+18.4%)",
            Some(("gpui-virtual-list-uplift-v1.tar.gz", SHA)),
        ),
        (
            "ord-tt-002",
            "Clear-Sign State-Machine Eval Suite",
            "Tempo MPP",
            "Evaluating",
            None,
        ),
    ]
    .into_iter()
    .map(|(id, title, rail, verdict, pkg)| TechtreeOrderItem {
        id: id.into(),
        title: title.into(),
        payment_rail: rail.into(),
        verdict: verdict.into(),
        package_ready: pkg.is_some(),
        package_filename: pkg.map(|(f, _)| f.into()),
        package_sha256: pkg.map(|(_, s)| s.into()),
        verified_saved_path: None,
    })
    .collect()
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
