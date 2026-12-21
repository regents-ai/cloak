//! Shared Cloak UI Kit — 4-layer deep declarative primitives over GPUI Kit `1.0+`.
//!
//! Zero service or `cloak-core` dependencies. See `CATALOG.md` for the 1-page agent reference:
//! - **Layer 1 (`shell`)**: `SidebarShell`, `NavRow`, `NavTreeRow`, `PageHeader`, `SectionTabs`,
//!   `InspectorDrawer`.
//! - **Layer 2 (`workbenches`)**: `CatalogWorkbench`, `FormPageBuilder`, `LedgerWorkbench`,
//!   `VaultWorkbench`, `StreamWorkbench`, `GalleryGrid`.
//! - **Layer 3 (`controls`)**: `Row`, `ToggleRow`, `ProgressRow`, `MetricStrip`, `MetricItem`,
//!   `MeterCard`, `VirtualList`, `StatusPill`, `PostureBanner`, `EmptyState`, `ConfirmSheet`,
//!   `SearchInput`, `CopySecretButton`, `Btn`, `UiSurface`.
//! - **Layer 4 (`tokens`, `assets`)**: `ThemeTokens`, `NoticeTone`, `PrivacyBadgeTone`,
//!   `ElementTier`, `AgentDetailsSpec`, `BreakUiMode`, `BreakUiHarness`, `SHOW_BREAK_UI`,
//!   `CloakAssets`, `BrandLogo`, `BrandMark`, `LucideIcon`, `Format`, `QrCard`, `QrMatrix`,
//!   `InputCap`, `TextareaCapGuard`, `WindowStore`, `WindowStateStore`, `WindowStoreGlobal`,
//!   `SphereViewRegistry`.

extern crate gpui_kit as gpui;

mod assets;
mod controls;
mod shell;
mod tokens;
mod workbenches;

// Layer 1 — Shell & Navigation
pub use shell::{InspectorDrawer, NavRow, NavTreeRow, PageHeader, SectionTabs, SidebarShell};

// Layer 2 — Full-Page Workbench Templates
pub use workbenches::{
    CatalogWorkbench, FormPageBuilder, GalleryGrid, LedgerWorkbench, StreamWorkbench,
    VaultWorkbench,
};

// Layer 3 — Composable Rows, Meters & Controls
pub use controls::{
    Btn, ConfirmSheet, CopySecretButton, EmptyState, MeterCard, MetricItem, MetricStrip,
    PostureBanner, ProgressRow, Row, SearchInput, StatusPill, ToggleRow, UiSurface, VirtualList,
};

// Layer 4 — Shared Tokens, Assets & Safety Utilities
pub use assets::{BrandLogo, BrandMark, CloakAssets, LucideIcon};
pub use tokens::{
    AgentDetailsSpec, BreakUiHarness, BreakUiMode, ElementTier, Format, InputCap, NoticeTone,
    PrivacyBadgeTone, QrCard, QrMatrix, SHOW_BREAK_UI, SphereViewRegistry, TextareaCapGuard,
    ThemeTokens, WindowStateStore, WindowStore, WindowStoreGlobal,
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
