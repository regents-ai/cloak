# `cloak-ui-kit` — 4-Layer Deep Primitives Catalog

A concise 1-page reference for humans and coding agents. `cloak-ui-kit` has **zero service or `cloak-core` dependencies** and consolidates ~132 former flat helpers into **~38 deep, composable primitives across 4 layers**.

---

## Layer 1 — Shell & Navigation (`shell.rs`)
| Primitive | Purpose |
| :--- | :--- |
| `SidebarShell` | Calm collapsible/stackable left sidebar (`width`, `top_padding`, optional `back_link`, header + action, `search`, `sub_header`, `scroll_handle`, categorized `section` / `section_with_action`, pinned `footer`). |
| `NavRow` | Borderless nav row with neutral active pill, leading icon/logo, `min_w_0` truncation, tabular `count`/`meta`, `live_dot`, `pinned`, and trailing slot. |
| `NavTreeRow` | Indented hierarchy row with subtle vertical guide rails (`depth * 14px`) for folders, projects, and notebooks. |
| `PageHeader` | Calm page/section header (`title`, `subtitle`, `mark`, `posture` pill, responsive `right` action bar). |
| `SectionTabs` | `segmented` (wide → tight → dropdown menu), `compact` (horizontal scroll), `choices`, `view_choices`, `horizontal_scroll`. |
| `InspectorDrawer` | Collapsible right-side drawer (`width`, `full_width`, title + `on_close`, optional `sub_bar`, scroll body). |

## Layer 2 — 5 Full-Page Workbench Templates (`workbenches.rs`)
| Primitive | Covers |
| :--- | :--- |
| `CatalogWorkbench` | Searchable/filterable catalog grid + empty recovery (`Local Models`, `Cloud Providers`, `MCP Hub`, `Regents Apps`, `Recipes`). Also exports `GalleryGrid`. |
| `FormPageBuilder` | Flat zero-nesting declarative sections & grouped rows (`.section`, `.kv`, `.sub`, `.action`, `.view_action`, `.view_switch`, `.toggle_row`, `.progress_row`, `.banner`, `.metrics`, `.meter_linear`, `.when`, `.when_some`, `.finish_scroll`) (`Settings`, `Local`, `Apps Rules`, `Cloud Provider Config`). |
| `LedgerWorkbench` | Responsive sidebar/compact-bar + header + notices + `MetricStrip` + toolbar + `VirtualList` (`Work`, `Regents`, `Apps Activity`, `Cloud Activity`). |
| `VaultWorkbench` | Self-custody rail shell with persistent toolbar/posture bar, sidebar, scroll sections, and modal clear-sign slot (`Private Funds`, `Recovery Vault`). |
| `StreamWorkbench` | 3-pane stream workbench: optional left `SidebarShell` + center stream/composer + optional right `InspectorDrawer` (`Chat`, `Nanocode`, `Notebooks`). |

## Layer 3 — Composable Rows, Meters & Controls (`controls.rs`)
| Primitive | Purpose |
| :--- | :--- |
| `Row` | Unified declarative row builder (`kv`, `kv_sub`, `custom`, `sub`, `action`, `view_action`, `switch`, `view_switch`, `check`, `selectable`, `status`, `privacy`). |
| `ToggleRow` | Compact sidebar/pool toggle row (leading icon/brand mark + label + optional sublabel + `Switch`). |
| `ProgressRow` | GPU-painted circular progress ring + title/subtitle + right-aligned tabular percent/score (`64%`, `96/100`). |
| `MetricStrip` / `MetricItem` | Responsive KPI strip with tabular numerals and `.primary()` emphasis differentiation. |
| `MeterCard` | Compact telemetry card: `MeterCard::linear` (Spend Guard / VRAM), `MeterCard::histogram` (24-bin mini bar chart), and `MeterCard::bar`. |
| `VirtualList` | Framed virtualized list (`fixed`, `flex`, `row`, `selectable_row`, `or_empty`). |
| `StatusPill` | Calm inline indicator (`StatusPill::label`, `StatusPill::dot`, `StatusPill::privacy`). |
| `PostureBanner` | Disciplined `NoticeTone` banner + optional `PrivacyBadgeTone` + action + `PostureBanner::stack`. |
| `EmptyState` | Centered/card empty & error guidance with optional icon, recovery CTA, `quiet_group`, and `padded_quiet`. |
| `ConfirmSheet` | `dialog` (standard centered GPUI `Dialog` frame), `modal`, `clamped_scroll` (viewport/zoom clamped), and `external_url` browser confirmation bar. |
| `SearchInput` | Pill search field (`SearchInput::field` with optional `⌘K` keycap, and window-keyed `SearchInput::keyed`). |
| `CopySecretButton` | Consistent copy button (`plain` icon, `labeled` icon+text, `view_plain` copy+toast, and `ephemeral` for auto-scrubbed secrets with checkmark swap). |
| `Btn` & `UiSurface` | Unified button hierarchy (`primary`, `ghost`, `of`, `act`, `view`, `choice`, `toggle`, `icon_choice`, `pair`) and neutral surfaces (`card`, `group_rows`, `scroll_pane`, `col`, `bar`, `selectable_text`, `selectable_mono`, `input_bar`, `checkbox`). |

## Layer 4 — Shared Tokens, Assets & Safety Utilities (`tokens.rs`, `assets.rs`)
| Primitive | Purpose |
| :--- | :--- |
| `ThemeTokens` | Calm neutral surface, active nav pill, hairline divider, varied radii (`6/8/10/12px`), and `tabular_nums()`. |
| `NoticeTone` / `PrivacyBadgeTone` | Strict semantic banner tones + Okabe-Ito colorblind-safe `[L]`/`[T]`/`[C]`/`[!]`/`[-]` pills. |
| `BrandMark` / `BrandLogo` / `CloakAssets` / `LucideIcon` | 38 embedded brand PNGs (auto-tinted templates) + 1,830+ Lucide SVGs + Regents Crown + zkAPI circle + Settings squircles. |
| `Format` | Grapheme-safe `middle_truncate`, `end_truncate`, `plural`, `thousands`, `bytes`, `usd_micros`, `pick`, `pipe_parse`. |
| `BreakUiMode` / `BreakUiHarness` / `SHOW_BREAK_UI` | Compile-time gated `/break-ui` toolbar, worst-case fixtures (`WORST_*`), and per-window mode store. |
| `AgentDetailsSpec` / `ElementTier` | Opt-in dual Human+Agent tooltip, badge, context badge, and copyable Markdown strip. |
| `QrCard` / `QrMatrix` | ISO/IEC 18004 EC-M QR encoding and solid-white quiet-zone card. |
| `InputCap` / `TextareaCapGuard` | Unicode-scalar input caps (`SHORT`, `NAME`, `PATH`, `PROMPT`, `LONG`) and safe textarea revert guard. |
| `WindowStore` / `SphereViewRegistry` | Per-window mount hooks, automatic window-close eviction, and compact label breakpoints. |
