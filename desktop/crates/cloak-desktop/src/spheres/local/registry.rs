//! Declarative 7-Pillar / 17-Page Local Workspace registry and shared `cloak-ui-kit` bridges.

use crate::spheres::local::state::{LocalUiState, local_ui_entity};
use crate::spheres::settings::SettingsAnchor;
use crate::workspace::WorkspaceWindow;
use cloak_core::security_profile::SecurityProfile;
use cloak_ui_kit::{
    AgentDetailsSpec, Btn, ConfirmSheet, CopySecretButton, ElementTier, EmptyState, LucideIcon,
    NoticeTone, PostureBanner, Row, SectionTabs, UiSurface, VirtualList,
};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, VirtualListScrollHandle,
    button::{Button, ButtonVariants as _},
    h_flex,
    popover::Popover,
    v_flex, v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LocalPillar {
    Models,
    Swarm,
    Files,
    VoiceMedia,
    InboxProfile,
    SecretsBroker,
    OfflinePacks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum LocalPage {
    #[default]
    Models,
    Engines,
    Studio,
    Benchmarks,
    Swarm,
    Library,
    Websites,
    Notebooks,
    Recipes,
    Voice,
    Media,
    Inbox,
    AiProfile,
    MemoryProjects,
    SecretsBroker,
    Datasets,
    Archive,
    LocalAccess,
    Overview,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PillarSpec {
    pub id: LocalPillar,
    pub element_id: &'static str,
    pub label: &'static str,
    pub icon: LucideIcon,
    pub default_page: LocalPage,
    pub pages: &'static [LocalPage],
}

#[derive(Debug, Clone)]
pub(crate) struct PageSpec {
    pub id: LocalPage,
    pub element_id: &'static str,
    pub pillar: LocalPillar,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub deep_link_aliases: &'static [&'static str],
    pub agent_details: AgentDetailsSpec,
}

impl PageSpec {
    pub(super) fn icon(&self) -> LucideIcon {
        match self.id {
            Pg::Models => LucideIcon::Cpu,
            Pg::Engines => LucideIcon::Play,
            Pg::Studio => LucideIcon::SlidersHorizontal,
            Pg::Benchmarks => LucideIcon::Activity,
            Pg::Swarm => LucideIcon::GitBranch,
            Pg::Library => LucideIcon::Library,
            Pg::Websites => LucideIcon::Globe,
            Pg::Notebooks => LucideIcon::FileText,
            Pg::Recipes => LucideIcon::Terminal,
            Pg::Voice => LucideIcon::Mic,
            Pg::Media => LucideIcon::Monitor,
            Pg::Inbox => LucideIcon::Inbox,
            Pg::AiProfile => LucideIcon::Users,
            Pg::MemoryProjects => LucideIcon::Folder,
            Pg::SecretsBroker => LucideIcon::KeyRound,
            Pg::Datasets => LucideIcon::HardDrive,
            Pg::Archive => LucideIcon::Download,
            Pg::LocalAccess => LucideIcon::ShieldCheck,
            Pg::Overview => LucideIcon::LayoutGrid,
        }
    }

    pub(super) fn value_card(&self) -> Option<cloak_ui_kit::IntegrationCard> {
        cloak_ui_kit::IntegrationCard::find(match self.id {
            Pg::Models => "local_models",
            Pg::Benchmarks => "cloak-benchmarks",
            Pg::Swarm => "local_swarm",
            Pg::Library => "local_library",
            Pg::Notebooks => "marimo_notebooks",
            Pg::Voice => "local_voice",
            Pg::SecretsBroker => "secrets_broker",
            Pg::Datasets => "offline-datasets",
            _ => self.element_id,
        })
    }
}

use LocalPage as Pg;
use LocalPillar as Pl;

const fn pillar(
    id: LocalPillar,
    element_id: &'static str,
    label: &'static str,
    icon: LucideIcon,
    pages: &'static [LocalPage],
) -> PillarSpec {
    PillarSpec {
        id,
        element_id,
        label,
        icon,
        default_page: pages[0],
        pages,
    }
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
const VOICE_MEDIA_PAGES: &[LocalPage] = &[Pg::Voice, Pg::Media];
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
const VOICE_MEDIA_PAGES: &[LocalPage] = &[Pg::Voice];

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
const VOICE_MEDIA_LABEL: &str = "Voice & Media";
#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
const VOICE_MEDIA_LABEL: &str = "Voice";

const fn page(
    (id, pillar): (LocalPage, LocalPillar),
    (element_id, agent_id): (&'static str, &'static str),
    title: &'static str,
    subtitle: &'static str,
    deep_link_aliases: &'static [&'static str],
    boundary: &'static str,
    mcp_tools: &'static [&'static str],
) -> PageSpec {
    PageSpec {
        id,
        element_id,
        pillar,
        title,
        subtitle,
        deep_link_aliases,
        agent_details: AgentDetailsSpec {
            element_id: agent_id,
            tier: ElementTier::Surface,
            boundary,
            mcp_tools,
        },
    }
}

pub(crate) const LOCAL_PILLARS: &[PillarSpec] = &[
    pillar(
        Pl::Models,
        "local-pillar-models",
        "Models",
        LucideIcon::Cpu,
        &[Pg::Models, Pg::Engines, Pg::Studio, Pg::Benchmarks],
    ),
    pillar(
        Pl::Swarm,
        "local-pillar-swarm",
        "Swarm",
        LucideIcon::GitBranch,
        &[Pg::Swarm],
    ),
    pillar(
        Pl::Files,
        "local-pillar-files",
        "Files",
        LucideIcon::Library,
        &[Pg::Library, Pg::Websites, Pg::Notebooks, Pg::Recipes],
    ),
    pillar(
        Pl::VoiceMedia,
        "local-pillar-voice-media",
        VOICE_MEDIA_LABEL,
        LucideIcon::AudioWaveform,
        VOICE_MEDIA_PAGES,
    ),
    pillar(
        Pl::InboxProfile,
        "local-pillar-inbox-profile",
        "Inbox & Profile",
        LucideIcon::Inbox,
        &[Pg::Inbox, Pg::AiProfile, Pg::MemoryProjects],
    ),
    pillar(
        Pl::SecretsBroker,
        "local-pillar-secrets",
        "Secrets & SSH",
        LucideIcon::KeyRound,
        &[Pg::SecretsBroker],
    ),
    pillar(
        Pl::OfflinePacks,
        "local-pillar-offline-packs",
        "Offline Packs",
        LucideIcon::HardDrive,
        &[Pg::Datasets, Pg::Archive, Pg::LocalAccess, Pg::Overview],
    ),
];

pub(crate) const LOCAL_PAGES: &[PageSpec] = &[
    page(
        (Pg::Models, Pl::Models),
        ("local-page-models", "local.models"),
        "Model library",
        "Find a model for this device, verify downloads and manage installed models.",
        &["models", "local-models"],
        "Local only blocks downloads",
        &["cloak_models_matrix", "cloak_models_adopt_scan"],
    ),
    page(
        (Pg::Engines, Pl::Models),
        ("local-page-engines", "local.engines"),
        "Engines",
        "Start a model or connect a server running on this device.",
        &["engines", "local-servers", "local-engines"],
        "External servers can forward requests",
        &["cloak_models_matrix"],
    ),
    page(
        (Pg::Studio, Pl::Models),
        ("local-page-studio", "local.studio"),
        "Model Studio",
        "Import a model, tune adapters and manage the model cache.",
        &["studio", "model-studio"],
        "Local files and optional Hugging Face downloads",
        &[
            "cloak_kv_cache_inspect",
            "cloak_speculative_check",
            "cloak_lora_plan_or_propose",
        ],
    ),
    page(
        (Pg::Benchmarks, Pl::Models),
        ("local-page-benchmarks", "local.benchmarks"),
        "Benchmarks",
        "Offline loopback speed and tool-calling suites with signed Ed25519 JCS receipts.",
        &["benchmarks", "bench"],
        "Strict loopback execution (0 bytes out); opt-in submit",
        &[],
    ),
    page(
        (Pg::Swarm, Pl::Swarm),
        ("local-page-swarm", "local.swarm"),
        "Swarm",
        "Offline Ed25519 witnessed catalog search, 8x HTTPS vs confined P2P, CoW cross-seeding, and cache export.",
        &["swarm", "openface", "pirateface"],
        "Offline witness snapshot; P2P requires explicit IP disclosure",
        &["cloak_swarm_status", "cloak_swarm_search"],
    ),
    page(
        (Pg::Library, Pl::Files),
        ("local-page-library", "local.files.library"),
        "Files & Search",
        "Approved local RAG folders, exact citations, renewal checks, and encrypted .cloaklibrary backups.",
        &["library", "files", "rag"],
        "Approved local folders only; secret files automatically excluded",
        &["cloak_search_library"],
    ),
    page(
        (Pg::Websites, Pl::Files),
        ("local-page-websites", "local.files.websites"),
        "Websites",
        "Save clean offline Markdown snapshots of documentation sites into your local Library.",
        &["websites", "web"],
        "Captures blocked in Local only; saved sites remain readable offline",
        &[],
    ),
    page(
        (Pg::Notebooks, Pl::Files),
        ("local-page-notebooks", "local.files.notebooks"),
        "Notebooks (marimo)",
        "Reactive Python marimo notebooks with inline diff gutter and external browser launch (never inline webview).",
        &["notebooks", "marimo"],
        "Source review in GPUI; live server launches in external window",
        &["cloak_notebook_list", "cloak_notebook_propose_cell_edit"],
    ),
    page(
        (Pg::Recipes, Pl::Files),
        ("local-page-recipes", "local.files.recipes"),
        "Recipes",
        "Privacy-scrubbed local datasets (ChatML, ShareGPT, DPO, GRPO) and repeatable folder workflows.",
        &["recipes"],
        "On-device secret & PII scrubbing before JSONL export",
        &[],
    ),
    page(
        (Pg::Voice, Pl::VoiceMedia),
        ("local-page-voice", "local.voice"),
        "Voice & Translate",
        "Supertonic offline text-to-speech, Voice Notes inbox, and Offline Translate with honest OS engine status.",
        &["voice", "translate"],
        "100% on-device speech and translation when engine pack is present",
        &[],
    ),
    page(
        (Pg::Media, Pl::VoiceMedia),
        ("local-page-media", "local.media"),
        "Media",
        "Local image, OCR, and transcript search powered by on-device vision models and OS indexers.",
        &["media", "photos"],
        "Local media folders only; zero cloud image uploads",
        &[],
    ),
    page(
        (Pg::Inbox, Pl::InboxProfile),
        ("local-page-inbox", "local.inbox"),
        "Private Inbox",
        "Capture local notes and transcripts with automatic .env and key-file refusal, then promote to Library.",
        &["inbox", "private-inbox"],
        "Refuses .env, .pem, .key, .p12, .kdbx, and .cloakvault files",
        &["cloak_write_draft"],
    ),
    page(
        (Pg::AiProfile, Pl::InboxProfile),
        ("local-page-ai-profile", "local.ai_profile"),
        "AI Profile",
        "How I work, Onefold v0.2.3 read-only import, lossless 500/1,200-char storage, and immediate revocation.",
        &["profile", "ai-profile", "aiprofile", "default"],
        "Host-owned preferences; never auto-writes external coding apps",
        &["cloak_get_profile"],
    ),
    page(
        (Pg::MemoryProjects, Pl::InboxProfile),
        ("local-page-memory-projects", "local.memory_projects"),
        "Memory & Projects",
        "Granted project folders, saved project profiles, and versioned Knowledge Snapshots with rollback.",
        &["projects", "memory", "memory-projects"],
        "Scoped folder grants and owner-only 0600 snapshot rollback",
        &["cloak_get_memory", "cloak_get_projects"],
    ),
    page(
        (Pg::SecretsBroker, Pl::SecretsBroker),
        ("local-page-secrets-broker", "local.secrets_broker"),
        "Secrets & SSH",
        "Per-request 1Password and hostbound SSH signing broker with nested offline-first Local PQC Audit.",
        &["secrets-broker", "secrets", "ssh", "pqc"],
        "Owner-only local sockets; zero plaintext credentials on agents",
        &[],
    ),
    page(
        (Pg::Datasets, Pl::OfflinePacks),
        ("local-page-datasets", "local.offline_packs"),
        "Pack library",
        "Categorized optional packs: Local AI, Private Cloud & Sealed Sandbox, and Private Money (Opt-in over Tor).",
        &["datasets", "offline", "packs"],
        "Private Money packs strictly require Tor; clearnet blocked in Local only",
        &[],
    ),
    page(
        (Pg::Archive, Pl::OfflinePacks),
        ("local-page-archive", "local.archive"),
        "Backup & Restore",
        "Export or restore an encrypted .cloaklibrary backup, or import chats from Cloak 0.11.x.",
        &["archive", "backup"],
        "AES-256-GCM + PBKDF2-HMAC-SHA256 cross-OS archive format",
        &[],
    ),
    page(
        (Pg::LocalAccess, Pl::OfflinePacks),
        ("local-page-local-access", "local.local_access"),
        "Local Access",
        "Loopback API binding, approved folder permissions, and Strict Offline Session status.",
        &["local-access", "access"],
        "127.0.0.1 loopback-only listener; owner-only authorization",
        &[],
    ),
    page(
        (Pg::Overview, Pl::OfflinePacks),
        ("local-page-overview", "local.overview"),
        "Summary",
        "Unified readiness snapshot across local models, packs, personal profile, inbox, and PQC posture.",
        &["overview", "summary"],
        "Read-only aggregated local status",
        &[],
    ),
];

impl WorkspaceWindow {
    pub(crate) fn update_local_ui(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut LocalUiState),
    ) {
        local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            f(s);
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn require_local_downloads_allowed(&mut self, cx: &mut Context<Self>) -> bool {
        if self.is_any_break_ui_active(cx) {
            return false;
        }
        let live = self.session.read(cx).clone();
        if live.locked || !self.service.snapshot().is_ok_and(|s| !s.locked) {
            self.set_local_status_notice(
                "Unlock Cloak before starting local downloads.".into(),
                cx,
            );
            return false;
        }
        if direct_downloads_allowed(live.security_profile, live.offline_session_enforced) {
            return true;
        }
        self.set_local_status_notice(
            blocked_download_reason(live.security_profile, live.offline_session_enforced),
            cx,
        );
        false
    }

    pub(crate) fn local_check_row(
        &self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        spec: (&'static str, &'static str, bool, bool),
        mutate: fn(&mut LocalUiState, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Row::check(
            title,
            sub,
            spec,
            cx.listener(move |this, checked: &bool, _, cx| {
                this.update_local_ui(cx, |state| mutate(state, *checked));
            }),
            cx,
        )
    }

    pub(crate) fn local_choice_row<T: Copy + PartialEq + 'static>(
        &self,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        spec: (&'static str, &[(T, &'static str)], T),
        mutate: fn(&mut LocalUiState, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Row::sub(
            title,
            sub,
            SectionTabs::view_choices(
                spec.0,
                spec.1,
                spec.2,
                move |this, val, cx| this.update_local_ui(cx, |s| mutate(s, val)),
                cx,
            ),
            cx,
        )
    }
}

pub(crate) fn pillar_spec(pillar: LocalPillar) -> &'static PillarSpec {
    LOCAL_PILLARS
        .iter()
        .find(|p| p.id == pillar)
        .unwrap_or(&LOCAL_PILLARS[0])
}

pub(crate) fn page_spec(page: LocalPage) -> &'static PageSpec {
    LOCAL_PAGES
        .iter()
        .find(|p| p.id == page)
        .unwrap_or(&LOCAL_PAGES[0])
}

pub(crate) fn resolve_page_from_route_alias(alias: &str) -> Option<LocalPage> {
    let needle = alias.trim().to_ascii_lowercase();
    let page = LOCAL_PAGES
        .iter()
        .find(|spec| spec.deep_link_aliases.contains(&needle.as_str()))
        .map(|spec| spec.id)?;
    if page == LocalPage::Media && !cloak_ui_kit::SHOW_BREAK_UI {
        return Some(LocalPage::Library);
    }
    Some(page)
}

pub(crate) fn direct_downloads_allowed(profile: SecurityProfile, offline_enforced: bool) -> bool {
    !offline_enforced && profile == SecurityProfile::PrivateCloud
}

pub(crate) fn blocked_download_reason(profile: SecurityProfile, offline_enforced: bool) -> String {
    if offline_enforced {
        return "Offline Session blocks downloads.".into();
    }
    match profile {
        SecurityProfile::LocalOnly => {
            "Local only blocks downloads. Use Normal Web or import from disk.".into()
        }
        SecurityProfile::AnonCloud => {
            "Direct downloads expose your IP address. Use Normal Web or import from disk.".into()
        }
        SecurityProfile::PrivateCloud => String::new(),
    }
}

fn row_scale(window: &Window) -> f32 {
    (f32::from(window.rem_size()) / 16.0).max(1.0)
}

const ROW_HEIGHT: f32 = 76.0;

pub(super) struct RowActions {
    pub primary: Option<Button>,
    pub more: Option<Div>,
}

impl From<Button> for RowActions {
    fn from(button: Button) -> Self {
        Self {
            primary: Some(button),
            more: None,
        }
    }
}

impl From<Div> for RowActions {
    fn from(group: Div) -> Self {
        Self {
            primary: None,
            more: Some(group),
        }
    }
}

pub(super) fn vrow_line(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    sub: impl Into<SharedString>,
    right: impl Into<RowActions>,
    _cx: &App,
) -> Stateful<Div> {
    let (id, title, sub) = (id.into(), title.into(), sub.into());
    let RowActions { mut primary, more } = right.into();
    // The list can be much narrower than the window. Use this row's allocated width.
    let row = canvas(
        move |bounds, window, cx| {
            let scale = row_scale(window);
            let mut actions = h_flex().min_w_0().gap(px(8.)).items_center();
            if bounds.size.width >= px(400.0 * scale)
                && let Some(button) = primary.take()
            {
                actions = actions.child(button.flex_shrink_0());
            }
            let trigger = Button::new("more")
                .ghost()
                .small()
                .w(px(32.))
                .label("…")
                .accessibility_label("More")
                .tooltip("More");
            let menu = Popover::new("row-actions")
                .anchor(Anchor::TopRight)
                .trigger(trigger)
                .w(px(340.).min(window.viewport_size().width - px(24.)))
                .child(
                    ConfirmSheet::clamped_scroll("row-actions-content", window)
                        .gap_2()
                        .when_some(primary, |el, button| el.child(button))
                        .when_some(more, |el, group| el.child(group))
                        .child(UiSurface::selectable_text(
                            "row-details",
                            format!("{title}\n{sub}"),
                            cx,
                        )),
                );
            let mut row = VirtualList::row(
                "line",
                (ROW_HEIGHT * scale).ceil(),
                cx.theme().border,
                title,
                Some(sub),
                actions.child(menu),
                cx,
            )
            .into_any_element();
            row.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            row
        },
        |_, mut row, window, cx| row.paint(window, cx),
    );
    div()
        .id(id)
        .w_full()
        .min_w_0()
        .h(rems(ROW_HEIGHT / 16.))
        .min_h(px(ROW_HEIGHT))
        .child(row.size_full())
}

pub(crate) fn download_settings_button(
    btn_id: String,
    kind: Btn,
    offline_enforced: bool,
    cx: &Context<WorkspaceWindow>,
) -> Button {
    let anchor = if offline_enforced {
        SettingsAnchor::OfflineSession
    } else {
        SettingsAnchor::Connections
    };
    Btn::v_win_act(
        btn_id,
        "Connection Settings",
        kind,
        move |this, w, cx| {
            if this.session.read(cx).locked || this.is_any_break_ui_active(cx) {
                return;
            }
            this.open_settings_at(anchor, w, cx);
        },
        cx,
    )
}

pub(crate) fn render_inline_mode_switch_bar(
    id: impl Into<ElementId>,
    action_label: &str,
    profile: SecurityProfile,
    offline_enforced: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let elem_id: ElementId = id.into();
    let btn_id = format!("{elem_id}-switch-btn");
    let switch_btn = download_settings_button(btn_id, Btn::Primary, offline_enforced, cx);
    let mode = if offline_enforced {
        "Offline session"
    } else if profile == SecurityProfile::LocalOnly {
        "Local only"
    } else {
        "Anonymous Cloud"
    };
    PostureBanner::new(NoticeTone::Neutral, format!("{action_label} · Paused"))
        .body(format!("{mode} blocks this connection."))
        .action(switch_btn)
        .render(cx)
        .id(elem_id)
}

fn wrappable_display_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len() + 32);
    for ch in url.chars() {
        out.push(ch);
        if matches!(ch, '/' | '-' | '?' | '&') {
            out.push('\u{200B}');
        }
    }
    out
}

pub(crate) fn render_wrapped_url_row(
    id: impl Into<ElementId>,
    label: &str,
    url: &str,
    cx: &Context<WorkspaceWindow>,
) -> Div {
    let elem_key = format!("{}", id.into());
    let click_url = url.to_owned();
    let notice_url = url.to_owned();
    UiSurface::bar()
        .items_start()
        .justify_between()
        .child(
            v_flex()
                .flex_1()
                .min_w(px(160.))
                .gap_0p5()
                .child(UiSurface::quiet(label.to_owned(), cx))
                .child(
                    div()
                        .id(format!("open-url-{elem_key}"))
                        .w_full()
                        .min_w_0()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(NoticeTone::InfoBlue.border_color(cx))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(click_url.clone()));
                            this.set_local_status_notice(
                                format!(
                                    "Copied verified URL to clipboard (open in your browser when online): {click_url}"
                                ),
                                cx,
                            );
                        }))
                        .child(wrappable_display_url(url)),
                ),
        )
        .child(CopySecretButton::view_plain(
            format!("copy-url-{elem_key}"),
            "Copy URL",
            url.to_owned(),
            false,
            move |this, cx| {
                this.set_local_status_notice(
                    format!("Copied download URL to clipboard: {notice_url}"),
                    cx,
                );
            },
            cx,
        ))
}

#[derive(IntoElement)]
struct VirtualRows<F: FnOnce(&mut Window, &mut App) -> Stateful<Div> + 'static>(F);

impl<F: FnOnce(&mut Window, &mut App) -> Stateful<Div> + 'static> RenderOnce for VirtualRows<F> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.0)(window, cx)
    }
}

pub(crate) fn render_virtual_rows<R, F>(
    id: impl Into<ElementId>,
    count: usize,
    row_height_px: f32,
    viewport_height_px: f32,
    scroll_handle: &VirtualListScrollHandle,
    cx: &mut Context<WorkspaceWindow>,
    render_row: F,
) -> AnyElement
where
    R: IntoElement + Styled,
    F: 'static + Fn(&mut WorkspaceWindow, usize, &mut Window, &mut Context<WorkspaceWindow>) -> R,
{
    let view = cx.entity();
    let scroll = scroll_handle.clone();
    let id = id.into();
    // These callers supply their own multi-line cards instead of vrow_line.
    let base = match id.to_string().as_str() {
        "models-virtual-list" | "pref-break-virtual" => row_height_px,
        "local-inbox-virtual" if row_height_px == 172.0 => row_height_px,
        _ => ROW_HEIGHT,
    };
    VirtualRows(move |window: &mut Window, cx: &mut App| {
        let height = (base * row_scale(window)).ceil();
        let last = window.use_keyed_state(format!("{id}-height"), cx, |_, _| Cell::new(height));
        let previous = last.read(cx).replace(height);
        if previous != height {
            // Scaling leaves row order unchanged. Keep the first visible item and its pixel inset.
            let offset = scroll.offset();
            let top = (-f32::from(offset.y)).max(0.);
            let first = (top / previous).floor();
            let inset = (top % previous).min(height - 1.);
            scroll.set_offset(point(offset.x, px(-(first * height + inset))));
        }
        let clamped_h = (count as f32 * height + 4.)
            .min(viewport_height_px)
            .max(height);
        let sizes = Rc::new(vec![size(px(0.), px(height)); count]);
        let frame_id = format!("{id}-frame");
        let list = v_virtual_list(view, id, sizes, move |this, range: Range<usize>, w, cx| {
            range
                .map(|ix| {
                    render_row(this, ix, w, cx)
                        .w_full()
                        .min_w_0()
                        .h(px(height))
                        .overflow_hidden()
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&scroll)
        .h(px(clamped_h))
        .w_full()
        .min_w_0();
        VirtualList::fixed(frame_id, clamped_h, list, cx).min_w_0()
    })
    .into_any_element()
}

pub(crate) fn render_virtual_or_empty<T, R, F>(
    rows: Vec<T>,
    empty: (
        &'static str,
        impl Into<SharedString>,
        impl Into<SharedString>,
        Option<AnyElement>,
    ),
    list_id: &'static str,
    heights: (f32, f32),
    scroll_handle: &VirtualListScrollHandle,
    cx: &mut Context<WorkspaceWindow>,
    render_item: F,
) -> AnyElement
where
    T: 'static,
    R: IntoElement + Styled,
    F: 'static
        + Fn(&mut WorkspaceWindow, &T, usize, &mut Window, &mut Context<WorkspaceWindow>) -> R,
{
    if rows.is_empty() {
        return EmptyState::new(empty.0, empty.1, empty.2)
            .maybe_action(empty.3)
            .render(cx)
            .into_any_element();
    }
    let count = rows.len();
    let shared = std::sync::Arc::new(rows);
    render_virtual_rows(
        list_id,
        count,
        heights.0,
        heights.1,
        scroll_handle,
        cx,
        move |this, ix, win, cx| render_item(this, &shared[ix], ix, win, cx),
    )
}
