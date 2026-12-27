//! Shared page and model search used by Settings, the command wheel and Quick Bar.

use super::SettingsAnchor as A;
use super::schema::split_pipe;
use cloak_platform::chrome::{
    AppsSubRoute, CloakDestination as D, CloudSubRoute, LocalSubRoute, PrivateFundsSubRoute,
    QuillSubRoute, WorkSubRoute,
};
use cloak_ui_kit::{BrandMark, LucideIcon};
use std::sync::OnceLock;

pub(crate) enum PageTarget {
    Section(A),
    Model,
    Page(D),
}

pub(crate) struct PageEntry {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub sphere_label: &'static str,
    pub squircle: (LucideIcon, u32, u32),
    pub pinned_in_general: bool,
    pub target: PageTarget,
    keywords: &'static str,
}

type CrossSpec = (&'static str, LucideIcon, u32, u32, bool, fn() -> D);

macro_rules! cross_rows {
    ($( $row:literal => $ic:ident ($c1:literal, $c2:literal) $pin:literal => $dest:expr; )+) => {
        &[$(($row, LucideIcon::$ic, $c1, $c2, $pin, (|| $dest) as fn() -> D)),+]
    };
}

pub(super) fn page_index() -> &'static [PageEntry] {
    use crate::spheres::cloud::{
        CloudProviderKey, cloud_provider_display_label, provider_sub_route,
    };
    static LIST: OnceLock<Vec<PageEntry>> = OnceLock::new();
    LIST.get_or_init(|| {
        let specs: &[CrossSpec] = cross_rows! {
            "cross-quill-chat|Quill · Chat|Resume a conversation with your local or cloud model|Quill"
                => MessagesSquare (0x9276CC, 0x5856D6) false => D::Chat { item_id: None };
            "cross-quill-today|Quill · Today|Check task results, pending reviews and market matches|Quill"
                => Activity (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Today };
            "cross-quill-agents|Quill · Agents|Supervise agents and review proposals, jobs and receipts|Quill"
                => Cable (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Agents };
            "cross-quill-memory|Quill · Memory|Find, correct or forget saved forecasts|Quill"
                => Cpu (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Memory };
            "cross-quill-predict|Quill · Predict|Match personal conviction and external research to prediction markets on paper|Quill"
                => Activity (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Predict };
            "cross-quill-research|Quill · Research|Explore Yukon, Patchbay and Techtree|Quill"
                => Compass (0x9276CC, 0x5856D6) false => D::Quill { sub: QuillSubRoute::Research };
            "cross-money-accounts|Money · Accounts|View wallets, signers and funding accounts|Money"
                => Landmark (0x007AFF, 0x5856D6) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Overview };
            "cross-money-coinbase|Money · Coinbase for Agents|Device Login, spot balances, x402 approvals and spending limits|Money"
                => Landmark (0x0052FF, 0x248A3D) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Coinbase };
            "cross-money-payments|Money · Payments|Review requests, fund AI, swap and inspect activity|Money"
                => Activity (0x007AFF, 0x5856D6) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Payments };
            "cross-money-private|Money · Private Money|Find privacy protocols and shielded wallets|Money"
                => ShieldLock (0x007AFF, 0x5856D6) false => D::PrivateFunds { sub: PrivateFundsSubRoute::PrivateMoney };
            "cross-local-swarm|Local · Swarm|Offline witnessed model catalog, 8x HTTPS vs confined P2P, and cache export|Local"
                => GitBranch (0x34C759, 0x30B0C7) true => D::Local { sub: LocalSubRoute::Swarm };
            "cross-local-models|Local · Models|Install, verify, and run on-device GGUF and MLX models privately|Local"
                => Cpu (0x34C759, 0x248A3D) false => D::Local { sub: LocalSubRoute::Models };
            "cross-local-engines|Local · Engines|TensorFold, mlx-serve, oMLX, Ollama and LM Studio|Local"
                => Activity (0x34C759, 0x248A3D) false => D::Local { sub: LocalSubRoute::Engines };
            "cross-local-studio|Local · Model Studio|Import models, inspect adapters and manage the KV cache|Local"
                => SlidersHorizontal (0x34C759, 0x30B0C7) false => D::Local { sub: LocalSubRoute::Studio };
            "cross-local-voice|Local · Voice & Dictation|On-device Supertonic 3 read-aloud and private dictation controls|Local"
                => AudioWaveform (0x007AFF, 0x30B0C7) false => D::Local { sub: LocalSubRoute::Voice };
            "cross-cloud-wallets|Wallets & Recovery|Manage accounts, app connections, backups and agent permissions|Cloud AI"
                => KeyRound (0x34C759, 0x007AFF) false => D::Cloud { sub: CloudSubRoute::Wallets };
            "cross-private-ppv2|Money · Privacy Pools v2|Shielded deposits and relayed withdrawals over isolated Tor|Money"
                => Shield (0xFF9500, 0xFF6B00) true => D::PrivateFunds { sub: PrivateFundsSubRoute::PrivacyPools };
            "cross-private-railgun|Money · RAILGUN|0zk shielded transfers with self-linkability checks over Tor|Money"
                => Shield (0x5856D6, 0xAF52DE) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Railgun };
            "cross-private-zcash|Money · Zcash|Orchard shielded ZEC with dedicated 24-word local recovery seed|Money"
                => ShieldCheck (0xFF9500, 0xE67E00) false => D::PrivateFunds { sub: PrivateFundsSubRoute::Zcash };
            "cross-private-pqai|Money · PQAI Ethereum|Post-quantum hegota-devnet-0 and EIP-8182 preview rail|Money"
                => Atom (0x30B0C7, 0x007AFF) false => D::PrivateFunds { sub: PrivateFundsSubRoute::PqaiEthereum };
            "cross-work-taskmarket|Work · Taskmarket & Idle Compute|Confined work tabs, bounties, and compute scheduling|Work"
                => Briefcase (0x007AFF, 0x32ADE6) true => D::work(WorkSubRoute::Taskmarket);
            "cross-work-darkbloom|Work · Darkbloom|Idle compute provider scheduling and local payout controls|Work"
                => Zap (0xAF52DE, 0xFF2D55) false => D::work(WorkSubRoute::Darkbloom);
            "cross-work-yukon|Work · Yukon|Local benchmark evaluation runs and trace export|Work"
                => Compass (0x30B0C7, 0x34C759) false => D::work(WorkSubRoute::Yukon);
            "cross-apps-firewall|Apps · Firewall & Secret Rules|Per-app routing, secret masking rules and tool permissions|Connected Apps"
                => Cable (0x70859E, 0x4D5C73) false => D::Apps { sub: AppsSubRoute::AppsAndRules };
        };
        let mut entries: Vec<_> = specs
            .iter()
            .map(|&(row, ic, c1, c2, pin, destination)| {
                let f = split_pipe::<4>(row);
                PageEntry {
                    id: f[0],
                    title: f[1],
                    subtitle: f[2],
                    sphere_label: f[3],
                    squircle: (ic, c1, c2),
                    pinned_in_general: pin,
                    target: PageTarget::Page(destination()),
                    keywords: "",
                }
            })
            .collect();
        entries.extend(CloudProviderKey::ALL.iter().map(|&key| PageEntry {
            id: key.id(),
            title: cloud_provider_display_label(key),
            subtitle: key.subtitle(),
            sphere_label: "Cloud",
            squircle: (LucideIcon::Cloud, 0x007AFF, 0x5856D6),
            pinned_in_general: matches!(key, CloudProviderKey::Zkapi | CloudProviderKey::Near),
            target: PageTarget::Page(D::Cloud { sub: provider_sub_route(key) }),
            keywords: key.id(),
        }));
        entries.extend(crate::spheres::local::model_names().map(|(id, title)| PageEntry {
            id, title,
            subtitle: "See size, requirements and installation options",
            sphere_label: "Local model",
            squircle: (LucideIcon::Cpu, 0x34C759, 0x248A3D),
            pinned_in_general: false,
            target: PageTarget::Model,
            keywords: id,
        }));
        entries.extend(super::schema::SEARCH_ROWS.iter().filter_map(|row| {
            let [id, title, subtitle, slug, keywords] = split_pipe::<5>(row);
            let anchor = A::from_slug(slug)?;
            if anchor == A::BreakUi && !cloak_ui_kit::SHOW_BREAK_UI {
                return None;
            }
            let meta = super::schema::tab_meta(anchor.pane());
            Some(PageEntry {
                id, title, subtitle,
                sphere_label: meta.title,
                squircle: BrandMark::settings_squircle_spec(meta.id),
                pinned_in_general: false,
                target: PageTarget::Section(anchor),
                keywords,
            })
        }));
        entries
    })
}

/// Keep exact words ahead of fragments like "tor" in "history".
fn page_match_rank(q: &str, title: &str, keywords: &str, rest: &str) -> Option<u8> {
    let title = title.to_lowercase();
    let words = |text: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|word| word == q)
    };
    if title == q {
        return Some(0);
    }
    if words(&title) {
        return Some(1);
    }
    if title.starts_with(q) {
        return Some(2);
    }
    if words(keywords) {
        return Some(3);
    }
    let rest = rest.to_lowercase();
    if words(&rest) {
        return Some(4);
    }
    if title.contains(q) {
        return Some(5);
    }
    if q.split_whitespace()
        .all(|w| title.contains(w) || rest.contains(w) || keywords.contains(w))
    {
        return Some(6);
    }
    // Acronyms and omitted vowels, e.g. "bndlss". Only use names for loose matches.
    let mut letters = title.chars();
    (q.chars().count() >= 3
        && !q.contains(char::is_whitespace)
        && q.chars().all(|c| letters.any(|ch| ch == c)))
    .then_some(7)
}

pub(crate) fn search_pages(query: &str) -> Vec<&'static PageEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for e in page_index() {
        let extra = if matches!(e.target, PageTarget::Model) {
            String::new()
        } else {
            format!("{} {}", e.sphere_label, e.subtitle)
        };
        if let Some(rank) = page_match_rank(&q, e.title, e.keywords, &extra) {
            hits.push((rank, e));
        }
    }
    hits.sort_by_key(|(rank, e)| (*rank, !matches!(e.target, PageTarget::Model)));
    hits.into_iter().map(|(_, entry)| entry).collect()
}
