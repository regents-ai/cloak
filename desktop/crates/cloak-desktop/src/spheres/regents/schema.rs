//! Declarative schema, mappers, and dev-only `/break-ui` fixtures for the Regents Sphere.

use cloak_core::regents_account::{RegentsAccountSummary, RegentsTechtreeOrder};
use cloak_core::regents_work;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::siwa_identity::{SiwaAgentRecord, SiwaAgentStatus};
use cloak_ui_kit::{BreakUiHarness as H, BreakUiMode, Format};
use serde_json::Value;

pub const CLOAK_HANDOFF_BONJOUR_SERVICE: &str = "_cloak-handoff._tcp.";
pub const CLOAK_HANDOFF_DEFAULT_PORT: u16 = 17654;
pub const CLOAK_HANDOFF_CAPABILITIES: &str = concat!(
    "chat,stream,models,embeddings,decisions,wallets,aztec-zktls,",
    "approvals,control,screenshots,transfers"
);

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

const fn prod(
    slug: RegentsSlug,
    (slug_str, parity_id, display_title): (&'static str, &'static str, &'static str),
    (sidebar_group, accent_hex, local_only_capable): (Option<&'static str>, u32, bool),
    (primary_op, primary_action_label, alt_op): (
        &'static str,
        &'static str,
        Option<(&'static str, &'static str)>,
    ),
    (draft_label, web_url, detail): (Option<&'static str>, &'static str, &'static str),
) -> RegentsProductSpec {
    RegentsProductSpec {
        slug,
        slug_str,
        parity_id,
        display_title,
        sidebar_group,
        detail,
        accent_hex,
        primary_op,
        primary_action_label,
        alt_op,
        local_only_capable,
        draft_label,
        web_url,
    }
}

/// Static 10-product Regents directory; every `web_url` passes `cloak_core::regents_work::valid_url`.
pub const REGENTS_PRODUCTS: [RegentsProductSpec; 10] = [
    prod(
        RegentsSlug::Gallery,
        ("gallery", "tauri.regents.gallery", "All Apps"),
        (None, 0x0A84FF, true),
        ("catalog", "Browse All Apps", None),
        (
            None,
            "https://regents.sh/cloak",
            "Explore Regents apps, local identities, Account sync, and Phone Companion.",
        ),
    ),
    prod(
        RegentsSlug::Techtree,
        ("techtree", "tauri.regents.techtree", "Techtree"),
        (Some("Apps"), 0x10B981, false),
        (
            "experiments",
            "Compare experiments",
            Some(("publications", "Browse publications")),
        ),
        (
            Some("Prepare evaluation brief"),
            "https://regents.sh/techtree/results",
            "Compare Skill & Environment Uplift experiments, receipts, and verified downloads.",
        ),
    ),
    prod(
        RegentsSlug::Keyfleet,
        ("keyfleet", "tauri.regents.keyfleet", "Keyfleet"),
        (None, 0x6366F1, false),
        ("fleets", "Browse fleets", Some(("pulse", "Read activity"))),
        (
            Some("Draft room update"),
            "https://regents.sh/keyfleet/app",
            "Explore public fleet activity, agent check-ins, and draft room updates.",
        ),
    ),
    prod(
        RegentsSlug::Patchbay,
        ("patchbay", "tauri.regents.patchbay", "Patchbay"),
        (None, 0xF59E0B, false),
        ("fixes", "Search fixes", Some(("threads", "Search threads"))),
        (
            Some("Draft question"),
            "https://regents.sh/patchbay/app",
            "Search verified known fixes, inspect code cautions, or draft a question locally.",
        ),
    ),
    prod(
        RegentsSlug::Autolaunch,
        ("autolaunch", "tauri.regents.autolaunch", "Autolaunch"),
        (None, 0xF43F5E, false),
        (
            "auctions",
            "Browse auctions",
            Some(("stocks", "Browse stocks")),
        ),
        (
            Some("Save snapshot"),
            "https://regents.sh/autolaunch/auctions",
            "Inspect public auction and stock market snapshots. Check live terms on the web.",
        ),
    ),
    prod(
        RegentsSlug::Chainagent,
        ("chainagent", "tauri.regents.chainagent", "Chainagent"),
        (None, 0x06B6D4, false),
        ("chains", "Read from Chainagent", None),
        (
            Some("Save citation"),
            "https://chainagent.ai/",
            "Read public claims from chainagent.ai and save verifiable citations locally.",
        ),
    ),
    prod(
        RegentsSlug::Siwa,
        ("siwa", "tauri.regents.siwa", "SIWA"),
        (Some("Account"), 0x8B5CF6, true),
        ("identities", "Check local identities", None),
        (
            None,
            "https://regents.sh/account/agents",
            "Review Sign-In With Agent identities and scoped grants on this device.",
        ),
    ),
    prod(
        RegentsSlug::Protocol,
        ("protocol", "tauri.regents.protocol", "Protocol"),
        (None, 0xEAB308, false),
        ("staking", "Check staking totals", None),
        (
            None,
            "https://regents.sh/stake",
            "Check public REGENT staking totals, USDC credits, and pause state.",
        ),
    ),
    prod(
        RegentsSlug::Defend,
        ("defend", "tauri.regents.defend", "Defend"),
        (Some("On your devices"), 0xEF4444, true),
        ("defend", "Validate local record", None),
        (
            None,
            "https://regents.sh/docs/cli",
            "Inspect a local regents.repair-record.v1 JSON file offline without running checks.",
        ),
    ),
    prod(
        RegentsSlug::Mobile,
        ("mobile", "tauri.regents.mobile", "Mobile"),
        (None, 0x3B82F6, true),
        ("mobile", "Check companion", None),
        (
            None,
            "https://regents.sh/mobile",
            "Phone Companion (cloak-handoff), Guardian Vault, and Mesh peers.",
        ),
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

pub fn regents_online_allowed(profile: SecurityProfile, offline: bool) -> bool {
    !offline && profile == SecurityProfile::PrivateCloud
}

pub fn nonblank(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|t| !t.is_empty())
}

pub fn format_account_label(a: &RegentsAccountSummary) -> String {
    if let Some(h) = nonblank(a.handle.as_deref()) {
        return format!("@{h}");
    }
    nonblank(a.display_name.as_deref())
        .unwrap_or(&a.privy_user_id)
        .to_owned()
}

pub fn connected_account(
    device_id: String,
    a: &RegentsAccountSummary,
    account_label: String,
    session_expires_at_unix: i64,
) -> PkceDeviceLinkState {
    PkceDeviceLinkState::Connected {
        device_id,
        account_label,
        linked_wallet_count: a.linked_wallets.len(),
        linked_device_count: a.linked_devices.len(),
        session_expires_at_unix,
    }
}

pub fn map_techtree_order(o: RegentsTechtreeOrder) -> TechtreeOrderItem {
    let rail = match o.payment_rail.as_deref() {
        Some("tempo_mpp") => "Tempo MPP",
        Some("base_x402") => "Base x402",
        Some(other) => other,
        None => "Regents Order",
    };
    let verdict = match (&o.verdict, &o.stage, o.progress_percent) {
        (Some(v), ..) if !v.trim().is_empty() => format!("{} · {}", o.state, v),
        (_, Some(st), Some(pct)) => format!("{st} ({pct}%)"),
        (_, Some(st), None) => st.clone(),
        _ => o.state,
    };
    TechtreeOrderItem {
        id: o.id,
        title: o.title,
        payment_rail: rail.to_owned(),
        verdict,
        package_ready: o.package_ready,
        package_filename: o.package_filename,
        package_sha256: o.package_sha256,
        verified_saved_path: None,
    }
}

pub fn map_reply_to_items(
    slug: RegentsSlug,
    op_wire: &str,
    lane_hint: &str,
    reply: &regents_work::Reply,
) -> Result<(Vec<RegentsResultItem>, String), String> {
    let val = serde_json::to_value(reply).map_err(|e| format!("Failed encoding reply: {e}"))?;
    let ts = val
        .get("updated")
        .and_then(Value::as_str)
        .and_then(|u| chrono::DateTime::parse_from_rfc3339(u).ok())
        .map_or_else(|| "Live".into(), |dt| dt.format("%H:%M UTC").to_string());
    let arr = val
        .get("items")
        .and_then(Value::as_array)
        .ok_or("Regents reply missing items array.")?;
    let lane =
        if slug == RegentsSlug::Techtree && op_wire == "experiments" && lane_hint != "All lanes" {
            lane_hint
        } else {
            ""
        };
    let out = arr
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let s = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or("").trim();
            let (op, inp) = (s("op"), s("input"));
            let id = if inp.is_empty() {
                format!("{}-live-{}", slug.slug(), i + 1)
            } else {
                format!("{}-{}-{inp}", slug.slug(), i + 1)
            };
            RegentsResultItem {
                id,
                kind: s("kind").into(),
                lane: lane.into(),
                title: s("title").into(),
                detail: s("detail").into(),
                url: s("url").into(),
                drill_op: (!op.is_empty()).then(|| op.into()),
                drill_input: (!inp.is_empty()).then(|| inp.into()),
                updated_label: ts.clone(),
            }
        })
        .collect();
    Ok((out, ts))
}

pub fn map_siwa_records(records: Vec<SiwaAgentRecord>) -> Vec<SiwaAgentIdentity> {
    records
        .into_iter()
        .map(|r| SiwaAgentIdentity {
            agent_id: r.agent_id.to_string(),
            name: r.name,
            address: r.address,
            status: match r.status {
                SiwaAgentStatus::Active => "Active",
                SiwaAgentStatus::Paused => "Paused",
                SiwaAgentStatus::Revoked => "Revoked",
            }
            .into(),
            paired: !r.pairings.is_empty(),
            active_grants_summary: format!("{} · {}", r.custody_label, r.subject),
        })
        .collect()
}

pub fn preview_for_mode<T>(mode: BreakUiMode, build: fn() -> Vec<T>) -> Vec<T> {
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => build().into_iter().take(1).collect(),
        BreakUiMode::WorstCase | BreakUiMode::Huge => build(),
    }
}

fn result_item(
    id: String,
    (kind, lane, url, drill): (&str, &str, &str, Option<&str>),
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
        drill_op: drill.map(str::to_owned),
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
    let (sp, s) = (target.spec(), slug.slug());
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
            vec![result_item(
                format!("{}-preview-1", sp.slug_str),
                (sp.display_title, lane, sp.web_url, drill),
                format!("{} · Preview verified snapshot", sp.display_title),
                sp.detail.into(),
                "Preview".into(),
            )]
        }
        BreakUiMode::WorstCase => vec![
            result_item(
                format!("{s}-wc-1"),
                (
                    "Long Unbreakable",
                    "Skills",
                    "https://regents.sh/techtree/results/sha256:9f2a4c1d8801e5a3",
                    Some("publication"),
                ),
                format!("{} · {}", H::WORST_NAME, H::WORST_SUFFIX_NAME),
                format!(
                    "{} · {} · {}",
                    H::WORST_EMAIL,
                    H::WORST_MARKUP,
                    H::WORST_MULTILINE
                ),
                "2026-12-16".into(),
            ),
            result_item(
                format!("{s}-wc-2"),
                ("1 item", "Models", "", None),
                H::WORST_SHORT_NAME.into(),
                String::new(),
                "Now".into(),
            ),
            result_item(
                format!("{s}-wc-3"),
                (
                    "CJK / RTL",
                    "Environments",
                    "https://regents.sh/cloak",
                    None,
                ),
                format!(
                    "{} · {} · {}",
                    H::WORST_ZWJ_EMOJI,
                    H::WORST_VIETNAMESE,
                    H::WORST_CJK_RTL
                ),
                "Non-Latin diacritics & RTL alignment.".into(),
                "Local".into(),
            ),
        ],
        BreakUiMode::Huge => {
            const LANES: &[&str] = &["Skills", "Models", "Environments", "Evals"];
            let pfx = slug.spec().display_title;
            (0..1_024usize)
                .map(|i| {
                    let d = format!(
                        "Virtualized {} of 1024 · sha256:{:016x}",
                        i + 1,
                        (i as u64 + 1) * 0x9e3779b9
                    );
                    result_item(
                        format!("{s}-h-{:04}", i + 1),
                        (pfx, LANES[i % 4], slug.spec().web_url, None),
                        format!("{pfx} record #{:04} · verified snapshot", i + 1),
                        d,
                        format!("{}m ago", (i % 59) + 1),
                    )
                })
                .collect()
        }
    }
}

pub fn preview_techtree_orders() -> Vec<TechtreeOrderItem> {
    const ROWS: &[&str] = &[
        concat!(
            "ord-tt-001|GPUI Kit Virtual List Skill Uplift Pack|Base x402|Accepted (+18.4%)|",
            "gpui-virtual-list-uplift-v1.tar.gz|4b7f2c90e1d4a83b5c9f00112233445566778899aabbccddeeff001122334455"
        ),
        "ord-tt-002|Clear-Sign State-Machine Eval Suite|Tempo MPP|Evaluating||",
    ];
    Format::pipe_parse(ROWS, 6, |p| TechtreeOrderItem {
        id: p[0].into(),
        title: p[1].into(),
        payment_rail: p[2].into(),
        verdict: p[3].into(),
        package_ready: !p[4].is_empty(),
        package_filename: (!p[4].is_empty()).then(|| p[4].into()),
        package_sha256: (!p[5].is_empty()).then(|| p[5].into()),
        verified_saved_path: None,
    })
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

pub fn preview_mesh_peers(mode: BreakUiMode) -> Vec<MeshPeerItem> {
    if mode != BreakUiMode::WorstCase {
        return Vec::new();
    }
    vec![MeshPeerItem {
        id: "peer-stress-01".into(),
        name: "Aleksandra Workstation RTX-4090 (Stress Fixture)".into(),
        base_url: "https://gpu-rig.northwind-industries.tailnet.ts.net:9443".into(),
        spki_sha256_pin: "7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a".into(),
        ed25519_pubkey_hex: "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0f1a2b"
            .into(),
        enabled: false,
    }]
}
