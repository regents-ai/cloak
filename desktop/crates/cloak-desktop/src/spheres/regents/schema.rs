//! Re-exports `cloak_pack_regents_network::directory` + GPUI `/break-ui` preview adapters.

pub use cloak_pack_regents_network::directory::{
    CLOAK_HANDOFF_BONJOUR_SERVICE, CLOAK_HANDOFF_CAPABILITIES, CLOAK_HANDOFF_DEFAULT_PORT,
    MeshPeerItem, PkceDeviceLinkState, REGENTS_PRODUCTS, RegentsLocalDraft, RegentsProductSpec,
    RegentsResultItem, RegentsSlug, SiwaAgentIdentity, TechtreeOrderItem, connected_account,
    format_account_label, map_siwa_records, nonblank, preview_mesh_peer_stress,
    preview_siwa_agents, preview_techtree_orders, read_defend_file, regents_online_allowed,
    validate_siwa_agent_name,
};
use cloak_ui_kit::{BreakUiHarness as H, BreakUiMode};

pub fn preview_for_mode<T>(mode: BreakUiMode, build: fn() -> Vec<T>) -> Vec<T> {
    match mode {
        BreakUiMode::Normal | BreakUiMode::Empty => Vec::new(),
        BreakUiMode::One => build().into_iter().take(1).collect(),
        BreakUiMode::WorstCase | BreakUiMode::Huge => build(),
    }
}

pub fn preview_mesh_peers(mode: BreakUiMode) -> Vec<MeshPeerItem> {
    if mode == BreakUiMode::WorstCase {
        preview_mesh_peer_stress()
    } else {
        Vec::new()
    }
}

fn item(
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
                format!("{} · {}", H::WORST_NAME, H::WORST_SUFFIX_NAME),
                format!(
                    "{} · {} · {}",
                    H::WORST_EMAIL,
                    H::WORST_MARKUP,
                    H::WORST_MULTILINE
                ),
                "2026-12-16".into(),
            ),
            item(
                format!("{s}-wc-2"),
                ("1 item", "Models", "", None),
                H::WORST_SHORT_NAME.into(),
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
                    item(
                        format!("{s}-h-{:04}", i + 1),
                        (pfx, LANES[i % 4], slug.spec().web_url, None),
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
