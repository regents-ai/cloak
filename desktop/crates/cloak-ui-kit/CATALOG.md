# `cloak-ui-kit` — 4-Layer Deep Primitives Catalog (`gpui-kit 1.1.0`)

A concise 1-page reference for humans and coding agents. `cloak-ui-kit` has **zero service or `cloak-core` dependencies** and provides **~40 deep, composable primitives across 4 layers** with native `gpui-kit 1.1.0` `accessibility_id` propagation and `LazyLock` tabular numerals.

---

## Layer 1 — Shell & Navigation (`shell.rs`)
| Primitive | Purpose |
| :--- | :--- |
| `SidebarShell` | Calm left sidebar (`Role::Navigation`, `width`, `top_padding`, `back_link`, header, `search`, `section`, `footer`). |
| `NavRow` | Borderless nav row with neutral active pill, icon/logo, `min_w_0` truncation, tabular `count`/`meta`, `live_dot`, `pinned`, `accessibility_id`. |
| `NavTreeRow` | Indented hierarchy row with vertical guide rails (`depth * 14px`), `aria_expanded`/`aria_selected`, and `accessibility_id`. |
| `PageHeader` | Calm page/section header (`title`, `subtitle`, `mark`, `posture` pill, responsive `right` action bar). |
| `SectionTabs` | `segmented` (wide → tight → dropdown menu), `compact` (horizontal scroll), `choices`, `view_choices`, `horizontal_scroll`. |
| `InspectorDrawer` | Right-side drawer (`Role::Complementary`, `width`, `full_width`, title + `on_close`, `sub_bar`, scroll body). |

## Layer 2 — 5 Full-Page Workbench Templates (`workbenches.rs`)
| Primitive | Covers |
| :--- | :--- |
| `CatalogWorkbench` | Searchable/filterable grid or virtualized list + optional split `detail_pane` + `header`/`header_action`/`notices`/`metrics`/`search_state` (`Local Models`, `Cloud Providers`, `MCP Hub`, `Regents Apps`, `Recipes`). Also exports `GalleryGrid`. |
| `FormPageBuilder` | Flat zero-nesting declarative sections & grouped rows (`.section`, `.kv`, `.kv_rows`, `.sub`, `.input`, `.input_action`, `.textarea`, `.secret_input`, `.switch`, `.view_switch`, `.check`, `.choices`, `.view_choices`, `.selectable`, `.copy_kv`, `.field_strip`, `.child`, `.action`, `.view_action`, `.toggle_row`, `.progress_row`, `.action_bar`, `.waterfall`, `.banner`, `.banners`, `.metrics`, `.meter_linear`, `.when`, `.when_some`, `.finish_scroll`). |
| `LedgerWorkbench` | Responsive sidebar/compact-bar + header + notices + `MetricStrip` + `facet_bar` + toolbar + virtualized list + optional split `detail_pane` + `action_bar` + right `drawer` (`Taskmarket`, `Yukon`, `POIDH`, `Arkhai`, `Pearl`, `IMD`, `Activity`, `Agent Home`). |
| `VaultWorkbench` | Self-custody rail shell (`-> Stateful<Div>`) with `sidebar`, `compact_bar`, `top_toolbar`, `header`, `balance_strip`, `notices`, `asset_section`, `tx_section`, `modal`, and `confirm_drawer` (`Wallets`, `Privacy Pools v2`, `Zcash`, `Tacit`, `Monerium`, `Swaps/Bridges`, `SEAL`, `Aztec`, `Zama`). |
| `StreamWorkbench` | 3-pane stream workbench: optional `left_sidebar` + `header`/`sub_bar`/`notices`/`stream_body`/`link_preview`/`composer` + optional `right_drawer` (`Chat`, `Nanocode`, `Notebooks`). |

## Layer 3 — Composable Rows, Meters & Controls (`controls.rs`, `value_card.rs`)
| Primitive | Purpose |
| :--- | :--- |
| `Row` | Declarative row builder (`kv`, `kv_sub`, `custom`, `sub`, `action`, `view_action`, `switch`, `view_switch`, `check`, `selectable`, `input`, `input_action`, `textarea`, `secret_input`, `copy_value`, `detail_badge`, `field_strip`). |
| `ToggleRow` | Compact toggle row (leading icon/brand mark + label + sublabel + `Switch` with default label, `accessibility_id`, & `.a11y(...)`). |
| `ProgressRow` | GPU-painted progress ring (`0..=1`, `NaN`/`Inf`-safe) + title/subtitle + right-aligned tabular percent/score. |
| `LuminousProgressRing` / `TransferRingCard` | GPU-animated comet progress ring (`motion.rs`) on `gpui_kit::base::motion::spring` + `AnimationExt`: cobalt sweep + bloom, halftone dot-matrix comet plume, indeterminate mode, spring `100% → ✓` completion morph, `reduce_motion` & zero-cost idle. |
| `MetricStrip` / `MetricItem` | Responsive KPI strip with tabular numerals, truncation safety, and `.primary()` emphasis. |
| `StepGuide` | Four illustrated steps play once in 2.4 seconds. Use `StepGuide::FILES.inline("library-steps", 0x548cfc)` for a replayable diagram or `card.inline_steps()` for a supported integration. The same steps run vertically on the card’s example side. Run `cargo run -p cloak-ui-kit --example steps -- --light` from `desktop`. Try `--dark` or `--reduce-motion` for the other previews. |
| `ValueCard` / `LocalAiCard` | A square illustration and one action for the whole card. Add `LocalAiCard::new("local-ai")` to a column to walk through a prompt, local processing and a reply. From `desktop`, run `cargo run -p cloak-ui-kit --example value_card`. Each page shows a five-second WGSL illustration. Use `-- --dark --reduce-motion` to preview the still artwork. |
| `IntegrationCard` / `INTEGRATION_CARDS` | Browse 106 entries with `cargo run -p cloak-ui-kit --example integrations` from `desktop`. Each card opens an offline example. Give the example its own short headline that names the task or question. The same renderer covers the nine Local page guides. With reduced motion, cards render one still. If hardware rendering is unavailable, cards keep their native marks. Use `IntegrationCard::find(id)` for a full card, `.info_button()` for a gallery tile or `.guide(cx)` for a page shortcut. Both shortcuts open the same example dialog. Give full cards at least 282 logical pixels of width. |
| `MeterCard` | Compact telemetry card: `MeterCard::linear` (Spend Guard / VRAM), `MeterCard::histogram` (24-bin), `MeterCard::bar`. |
| `VirtualList` | Framed virtualized list (`fixed`, `flex`, `uniform`, `uniform_or_empty`, `row`, `selectable_row`, `or_empty`). |
| `StatusPill` | Calm inline indicator (`StatusPill::label`, `StatusPill::dot`, `StatusPill::privacy`). |
| `PostureBanner` | Disciplined `NoticeTone` banner + optional `PrivacyBadgeTone` + action + `PostureBanner::stack`. |
| `EmptyState` | Centered/card empty & error guidance with optional icon, recovery CTA, `quiet_group`, and `padded_quiet`. |
| `ConfirmSheet` / `ClearSignSheet` | `dialog` (centered GPUI `Dialog`), `modal` (`Role::Dialog`), `clamped_scroll`, `inline`, `external_url`, and builder `clear_sign` (posture, KV fields, warning, `.checks`/`.extra`, `ActionBar`). |
| `SearchInput` | Pill search field (`SearchInput::field` with `accessibility_id` + optional `⌘K` keycap, and window-keyed `SearchInput::keyed`). |
| `CopySecretButton` | Consistent copy button (`plain` icon, `labeled` icon+text, `view_plain` copy+toast, and `ephemeral` for auto-scrubbed secrets). |
| `ActionBar` | Responsive action strip (`.leading`, `.secondary`/`.secondaries`, `.danger`/`.maybe_danger`, `.primary`/`.maybe_primary`, `.compact`, `.padded`, `.bordered_top`, `.when`). |
| `WaterfallTierList` | Multi-Tier Cloud Waterfall list (`WaterfallTier` + `TierStrategy::{Priority, WeightedRoundRobin, FailoverOnly}` + `.posture` + `WaterfallEntry` with `.weight_pct`, `.meta`, and `TierCooldown` badges). |
| `Btn` & `UiSurface` | Unified button hierarchy (`primary`, `ghost`, `of`, `act`, `view`, `choice`, `toggle`, `icon_choice`, `pair`) and neutral surfaces (`card`, `group_rows`, `scroll_pane`, `col`, `bar`, `selectable_text`, `selectable_mono`, `input_bar`, `flex_input`, `masked_input`, `labeled_input`, `kv_inline_chips`, `link_hover_bar`, `checkbox`). |

## Layer 4 — Shared Tokens, Assets & Safety Utilities (`tokens.rs`, `assets.rs`)
| Primitive | Purpose |
| :--- | :--- |
| `ThemeTokens` | Calm neutral surface, active nav pill, hairline divider, varied radii (`6/8/10/12px`), and `LazyLock` `tabular_nums()`. |
| `a11y_id_from_element_id` | Extracts stable `AXIdentifier` / `AutomationId` / AT-SPI id from `ElementId` for `gpui-kit 1.1.0`. |
| `NoticeTone` / `PrivacyBadgeTone` | Strict semantic banner tones + Okabe-Ito colorblind-safe `[L]`/`[T]`/`[C]`/`[!]`/`[-]` pills. |
| `BrandMark` / `BrandLogo` / `CloakAssets` / `LucideIcon` | 41 embedded brand PNGs (auto-tinted templates) + 1,830+ Lucide SVGs + Regents Crown + zkAPI circle + Settings squircles. |
| `Format` | Grapheme-safe `middle_truncate`, `end_truncate`, `plural`, `thousands`, `bytes`, `usd_micros`, `countdown`, `pick`, `pipe_parse`. |
| `BreakUiMode` / `BreakUiHarness` / `SHOW_BREAK_UI` | Compile-time gated `/break-ui` toolbar, worst-case fixtures (`WORST_*`), and per-window mode store. |
| `AgentDetailsSpec` / `ElementTier` | Opt-in dual Human+Agent tooltip, badge, context badge, and copyable Markdown strip. |
| `QrCard` / `QrMatrix` | ISO/IEC 18004 EC-M QR encoding and solid-white quiet-zone card. |
| `InputCap` / `TextareaCapGuard` | Unicode-scalar input caps (`SHORT`, `NAME`, `PATH`, `PROMPT`, `LONG`) and safe textarea revert guard. |
| `WindowStore` / `SphereViewRegistry` | Per-window mount hooks, automatic window-close eviction, and compact label breakpoints. |
