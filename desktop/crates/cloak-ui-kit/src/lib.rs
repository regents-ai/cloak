//! Shared Cloak UI Kit — 4-layer deep declarative primitives over GPUI Kit `1.1+`.
//!
//! Zero service or `cloak-core` dependencies. See `CATALOG.md` for the 1-page reference across
//! Layer 1 (`shell`), Layer 2 (`workbenches`), Layer 3 (`controls`), and Layer 4 (`tokens`/`assets`).

extern crate gpui_kit as gpui;

macro_rules! builder_struct {
    (
        $(#[$meta:meta])*
        pub struct $name:ident (
            $( $arg:ident : $aty:ty => $req:ident : $rty:ty = $conv:expr ),* $(,)?
        ) { $($rest:tt)* }
    ) => {
        builder_struct!(
            @go [[$(#[$meta])*] $name [$( ($arg : $aty => $req : $rty = $conv) )*]]
            [] [] [] $($rest)*
        );
    };
    (
        @go [[$(#[$meta:meta])*] $name:ident
            [$( ($arg:ident : $aty:ty => $req:ident : $rty:ty = $conv:expr) )*]]
        [$( $f:ident : $ft:ty ),* $(,)?]
        [$( $if:ident : $iv:expr ),* $(,)?]
        [$( $set:tt )*]
    ) => {
        $(#[$meta])*
        pub struct $name { $( $req: $rty, )* $( $f: $ft, )* }
        impl $name {
            pub fn new($($arg: $aty),*) -> Self {
                Self { $( $req: $conv, )* $( $if: $iv, )* }
            }
            $($set)*
        }
    };
    (@go $h:tt [$($f:tt)*] [$($i:tt)*] [$($s:tt)*]
        priv $k:ident : $t:ty = $v:expr; $($r:tt)*
    ) => {
        builder_struct!(@go $h [$($f)* $k : $t,] [$($i)* $k : $v,] [$($s)*] $($r)*);
    };
    (@go $h:tt [$($f:tt)*] [$($i:tt)*] [$($s:tt)*]
        val $k:ident : $t:ty = $v:expr; $($r:tt)*
    ) => {
        builder_struct!(@go $h [$($f)* $k : $t,] [$($i)* $k : $v,]
            [$($s)* pub fn $k(mut self, val: $t) -> Self { self.$k = val; self }] $($r)*);
    };
    (@go $h:tt [$($f:tt)*] [$($i:tt)*] [$($s:tt)*] opt $k:ident : $t:ty; $($r:tt)*) => {
        builder_struct!(@go $h [$($f)* $k : Option<$t>,] [$($i)* $k : None,]
            [$($s)* pub fn $k(mut self, val: $t) -> Self { self.$k = Some(val); self }] $($r)*);
    };
    (@go $h:tt [$($f:tt)*] [$($i:tt)*] [$($s:tt)*]
        opt_into $k:ident $(, $mb:ident)? : $t:ty; $($r:tt)*
    ) => {
        builder_struct!(@go $h [$($f)* $k : Option<$t>,] [$($i)* $k : None,]
            [$($s)*
                pub fn $k(mut self, val: impl Into<$t>) -> Self {
                    self.$k = Some(val.into()); self
                }
                $( pub fn $mb(mut self, val: Option<$t>) -> Self { self.$k = val; self } )?
            ] $($r)*);
    };
    (@go $h:tt [$($f:tt)*] [$($i:tt)*] [$($s:tt)*]
        opt_el $k:ident $(, $mb:ident)?; $($r:tt)*
    ) => {
        builder_struct!(@go $h [$($f)* $k : Option<gpui_kit::AnyElement>,] [$($i)* $k : None,]
            [$($s)*
                pub fn $k(mut self, el: impl gpui_kit::IntoElement) -> Self {
                    self.$k = Some(el.into_any_element()); self
                }
                $( pub fn $mb(mut self, v: Option<gpui_kit::AnyElement>) -> Self {
                    self.$k = v; self
                } )?
            ] $($r)*);
    };
    (@go $h:tt [$($f:tt)*] [$($i:tt)*] [$($s:tt)*]
        vec_el $ext:ident $(, $push:ident)?; $($r:tt)*
    ) => {
        builder_struct!(@go $h [$($f)* $ext : Vec<gpui_kit::AnyElement>,] [$($i)* $ext : Vec::new(),]
            [$($s)*
                pub fn $ext(mut self, els: impl IntoIterator<Item = gpui_kit::AnyElement>) -> Self {
                    self.$ext.extend(els); self
                }
                $( pub fn $push(mut self, el: impl gpui_kit::IntoElement) -> Self {
                    self.$ext.push(el.into_any_element()); self
                } )?
            ] $($r)*);
    };
    (@go $h:tt [$($f:tt)*] [$($i:tt)*] [$($s:tt)*] flag $k:ident; $($r:tt)*) => {
        builder_struct!(@go $h [$($f)* $k : bool,] [$($i)* $k : false,]
            [$($s)* pub fn $k(mut self) -> Self { self.$k = true; self }] $($r)*);
    };
}

mod assets;
mod controls;
mod duet;
mod motion;
mod shell;
mod tokens;
mod value_card;
mod workbenches;

pub use assets::{BrandLogo, BrandMark, CloakAssets, LucideIcon};
pub use controls::{
    ActionBar, Btn, ClearSignSheet, ConfirmSheet, CopySecretButton, EmptyState, MeterCard,
    MetricItem, MetricStrip, PageTour, PageTourStep, PostureBanner, ProgressRow, Row, SearchInput,
    StatusPill, TierCooldown, TierStrategy, ToggleRow, UiSurface, VirtualList, WaterfallEntry,
    WaterfallTier, WaterfallTierList,
};
pub use duet::VoiceContours;
pub use motion::{LuminousProgressRing, TransferRingCard, luminous_transfer_pill};
pub use shell::{InspectorDrawer, NavRow, NavTreeRow, PageHeader, SectionTabs, SidebarShell};
pub use tokens::{
    AgentDetailsSpec, BreakUiHarness, BreakUiMode, ElementTier, Format, InputCap, NoticeTone,
    PrivacyBadgeTone, QrCard, QrMatrix, SHOW_BREAK_UI, SphereViewRegistry, TextareaCapGuard,
    ThemeTokens, WindowStateStore, WindowStore, WindowStoreGlobal, a11y_id_from_element_id,
};
pub use value_card::{INTEGRATION_CARDS, IntegrationCard, LocalAiCard, StepGuide, ValueCard};
pub use workbenches::{
    CatalogWorkbench, FormPageBuilder, GalleryGrid, LedgerWorkbench, StreamWorkbench,
    VaultWorkbench,
};

#[cfg(test)]
mod tests {
    use super::{
        AgentDetailsSpec, BreakUiHarness, BreakUiMode, ElementTier, Format, NoticeTone,
        PrivacyBadgeTone, QrCard, TextareaCapGuard,
    };

    #[::core::prelude::v1::test]
    fn truncators_preserve_grapheme_boundaries() {
        assert_eq!(Format::end_truncate("hello", 0), "");
        assert_eq!(Format::end_truncate("hello", 1), "…");
        assert_eq!(Format::end_truncate("hello", 5), "hello");
        assert_eq!(Format::end_truncate("hello world", 6), "hello…");
        assert_eq!(
            Format::end_truncate(BreakUiHarness::WORST_ZWJ_EMOJI, 3),
            "👩🏽‍💻 …"
        );
        assert_eq!(Format::middle_truncate("abcdef", 6), "abcdef");
        assert_eq!(Format::middle_truncate("abcdefghij", 5), "ab…ij");
        assert_eq!(Format::middle_truncate("abcdefghij", 2), "a…");
    }

    #[::core::prelude::v1::test]
    fn numeric_and_plural_formatters_avoid_drift() {
        assert_eq!(Format::plural(0, "item", "items"), "0 items");
        assert_eq!(Format::plural(1, "item", "items"), "1 item");
        assert_eq!(Format::plural(1_284, "row", "rows"), "1,284 rows");
        assert_eq!(Format::thousands(0), "0");
        assert_eq!(Format::thousands(1_000_000), "1,000,000");
        assert_eq!(Format::bytes(512), "512 B");
        assert_eq!(Format::bytes(1024), "1.0 KB");
        assert_eq!(Format::bytes(1024 * 1024 * 2), "2.0 MB");
        assert_eq!(Format::usd_micros(0), "$0.00");
        assert_eq!(Format::usd_micros(50), "<$0.0001");
        assert_eq!(Format::usd_micros(4_200), "$0.0042");
        assert_eq!(Format::usd_micros(1_234_560_000), "$1,234.56");
    }

    #[::core::prelude::v1::test]
    fn widget_helpers_pipe_parse_pick_cap_guard_and_qr() {
        let parsed = Format::pipe_parse(&["a|1|ok", "too-short", "b|2|yes"], 3, |p| {
            (p[0].to_owned(), p[1].parse::<u32>().unwrap_or(0))
        });
        assert_eq!(parsed, vec![("a".into(), 1), ("b".into(), 2)]);
        assert_eq!(Format::pick(true, "yes", "no"), "yes");
        assert_eq!(Format::pick(false, "yes", "no"), "no");

        let guard = TextareaCapGuard::default();
        assert_eq!(guard.sync("first"), "");
        assert_eq!(guard.sync("second"), "first");

        let qr = QrCard::encode(b"cloak://local/models").expect("encode qr");
        assert!(qr.size >= 21);
    }

    #[::core::prelude::v1::test]
    fn design_tokens_and_agent_details_cover_all_variants() {
        assert_eq!(BreakUiMode::ALL.len(), 5);
        assert_eq!(PrivacyBadgeTone::LocalOnly.shape_marker(), "[L]");
        assert_ne!(
            NoticeTone::LiveGreen.border_hex(true),
            NoticeTone::LiveGreen.border_hex(false)
        );
        let spec = AgentDetailsSpec {
            element_id: "chat-composer",
            tier: ElementTier::Action,
            boundary: "Local",
            mcp_tools: &["cloak_chat_send"],
        };
        let md = spec.markdown_summary();
        assert!(md.contains("`chat-composer` (Action)"));
        assert!(md.contains("cloak_chat_send"));
    }
}
