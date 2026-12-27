//! Provider gallery captions and privacy filters.

use super::{CloudProviderKey, CloudProviderSchema, CloudUiState, tag_accent_hex};
use cloak_core::provider_registry::{
    CloudPrivacyTag, EvaluatedPrivacyTaxonomy, EvaluatedProviderMode, ModelStyleTag,
};
use cloak_ui_kit::UiSurface;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(super) fn provider_card_copy(
    schema: &CloudProviderSchema,
    ui: &CloudUiState,
    mode: Option<&EvaluatedProviderMode>,
    multi_mode_filtered: bool,
) -> (SharedString, Option<&'static str>) {
    let (desc, warn): (&'static str, Option<&'static str>) = match schema.key {
        CloudProviderKey::Zkapi => (
            "One-time ETH tickets over Tor",
            (!schema.platform_supported).then_some("Requires a Mac with Apple silicon"),
        ),
        CloudProviderKey::Near => ("Hardware-attested TEE · E2EE v4", None),
        CloudProviderKey::Fireworks => ("Audited Serverless ZDR · Trail of Bits", None),
        CloudProviderKey::Lutheos => ("Normal & Abliterated · Contract ZDR", None),
        CloudProviderKey::Morph => ("Fast open models & privileged abliterated", None),
        CloudProviderKey::Fluence => ("Zero retention required", None),
        CloudProviderKey::OffRouter => ("Prepaid · Privacy varies by model", None),
        CloudProviderKey::Dolphin => ("Lighthouse GPUs · OpenRouter ZDR fallback", None),
        CloudProviderKey::Phala => ("Hardware-attested TEE · ZDR", None),
        CloudProviderKey::Orbio => ("Attested Incognito TEE & Gateway", None),
        CloudProviderKey::OpenGradient => ("OHTTP forwarding · Base $OPG x402", None),
        CloudProviderKey::Venice => (
            match (ui.venice_pays_with_key, ui.venice_all_tiers) {
                (true, true) => "DIEM / credits · All tiers",
                (true, false) => "DIEM / credits · Private ZDR",
                (false, true) => "Base USDC · All tiers",
                (false, false) => "Base USDC · Private ZDR",
            },
            ui.venice_all_tiers
                .then_some("Anonymized tiers may retain prompts"),
        ),
        CloudProviderKey::Surplus => (
            if ui.surplus_require_zdr {
                "500+ models · Base USDC · Zero retention"
            } else {
                "500+ models · Base USDC or key"
            },
            None,
        ),
        CloudProviderKey::Pearl => ("Prepaid USD · Global / EU", None),
        CloudProviderKey::Boundless => ("Base · Tempo · API key · Varies by model", None),
        CloudProviderKey::PrimeInference => ("Prime Hosted & Gateway · API key", None),
        CloudProviderKey::OpenRouter => (
            if ui.openrouter_require_zdr {
                "Zero retention required · OAuth or API key"
            } else {
                "Multi-host router · OAuth or key"
            },
            None,
        ),
        CloudProviderKey::Engy => (
            if ui.engy_require_zdr {
                "Certified ZDR · Bittensor SN53"
            } else {
                "Worker pool · Bittensor SN53"
            },
            None,
        ),
        CloudProviderKey::DeepInfra => (
            "Direct open-model API",
            Some("Third-party retention applies"),
        ),
        CloudProviderKey::AkashMl => (
            "Managed AkashML credits",
            Some("30-day error-log retention applies"),
        ),
        CloudProviderKey::Malibu => ("Apple Silicon MLX inference pool", None),
        CloudProviderKey::Antseed => ("Peer-to-peer local inference routing", None),
        CloudProviderKey::Chutes => (
            "Standard HTTPS · Bittensor SN64",
            ui.chutes_e2ee_enabled
                .then_some("E2EE enclave mode unavailable"),
        ),
        CloudProviderKey::Blackthorn => ("Local bridge encrypts prompts · Arcium", None),
        CloudProviderKey::Gray => (
            "Multi-host model router",
            Some("Hosts read prompts · receipts unverified"),
        ),
    };
    let warn =
        warn.or_else(|| (!schema.platform_supported).then_some("Unavailable on this platform"));
    let line: SharedString = match mode {
        Some(m) if multi_mode_filtered && schema.key != CloudProviderKey::Boundless => {
            format!("Via {}", m.label).into()
        }
        _ => desc.into(),
    };
    (line, warn)
}

pub(super) fn render_card_type_dots<V: 'static>(
    (key, mode, model_styles): (
        CloudProviderKey,
        Option<&EvaluatedProviderMode>,
        &[ModelStyleTag],
    ),
    (taxonomy, ui): (&EvaluatedPrivacyTaxonomy, &CloudUiState),
    (dark, pinned): (bool, bool),
    (on_tag, on_style): (
        impl Fn(CloudPrivacyTag, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(ModelStyleTag, &mut V, &mut Context<V>) + 'static,
    ),
    cx: &mut Context<V>,
) -> Div {
    let selected = &ui.selected_tags;
    let selected_styles = &ui.selected_model_styles;
    let tags: &[CloudPrivacyTag] = mode
        .filter(|m| !m.enforced_tags.is_empty())
        .map(|m| m.enforced_tags.as_slice())
        .unwrap_or(if key == CloudProviderKey::Zkapi {
            &[]
        } else {
            &[CloudPrivacyTag::Standard]
        });
    let mode_note = mode.map(|m| format!(" ({})", m.label)).unwrap_or_default();
    let has_abliterated = model_styles.contains(&ModelStyleTag::Abliterated);
    h_flex()
        .flex_1()
        .min_w_0()
        .flex_wrap()
        .justify_end()
        .items_center()
        .pt(px(2.))
        .gap(px(2.))
        .when(pinned, |el| el.pr(px(12.)))
        .children(tags.iter().filter_map(|&tag| {
            let meta = taxonomy.tags.iter().find(|t| t.id == tag)?;
            let dimmed = !selected.is_empty() && !selected.contains(&tag);
            let mut color = Hsla::from(rgb(tag_accent_hex(meta, dark)));
            color.a = if dimmed { 0.35 } else { 0.95 };
            let boundless_zdr = key == CloudProviderKey::Boundless && tag == CloudPrivacyTag::Zdr;
            let short = if boundless_zdr {
                "Varies"
            } else {
                match tag {
                    CloudPrivacyTag::AnonNet => "Anon",
                    CloudPrivacyTag::E2ee => "E2EE",
                    CloudPrivacyTag::Attested => "Attested",
                    CloudPrivacyTag::Zdr => "ZDR",
                    CloudPrivacyTag::Standard => "Std",
                }
            };
            let tip = if boundless_zdr {
                "Retention varies by model · Boundless keeps no prompt logs".to_owned()
            } else {
                meta.label.clone()
            };
            let a11y = format!("Filter by {tip} · {}{mode_note}", key.short_label());
            let fg = if dimmed {
                cx.theme().muted_foreground
            } else {
                cx.theme().foreground
            };
            let on_tag = on_tag.clone();
            Some(
                Button::new(format!("provider-tag-{}-{tag:?}", key.id()))
                    .ghost()
                    .xsmall()
                    .px(px(5.))
                    .h(px(20.))
                    .active(|s| s.opacity(0.88))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(color.opacity(if dimmed { 0.2 } else { 0.45 }))
                    .bg(color.opacity(if dimmed { 0.05 } else { 0.14 }))
                    .accessibility_label(a11y)
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        on_tag(tag, this, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.))
                            .child(div().size(px(5.)).rounded_full().flex_shrink_0().bg(color))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_medium()
                                    .text_color(fg)
                                    .child(short),
                            ),
                    ),
            )
        }))
        .when(has_abliterated, |row| {
            let style = ModelStyleTag::Abliterated;
            let dimmed = !selected_styles.is_empty() && !selected_styles.contains(&style);
            let mut color = Hsla::from(rgb(style.accent_hex(dark)));
            color.a = if dimmed { 0.35 } else { 0.95 };
            let fg = if dimmed {
                cx.theme().muted_foreground
            } else {
                cx.theme().foreground
            };
            row.child(
                Button::new(format!("provider-style-{}-Abliterated", key.id()))
                    .ghost()
                    .xsmall()
                    .px(px(5.))
                    .h(px(20.))
                    .active(|s| s.opacity(0.88))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(color.opacity(if dimmed { 0.2 } else { 0.45 }))
                    .bg(color.opacity(if dimmed { 0.05 } else { 0.14 }))
                    .accessibility_label(format!(
                        "Filter by abliterated models · {}",
                        key.short_label()
                    ))
                    .tooltip("Abliterated models")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        on_style(style, this, cx);
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.))
                            .child(div().size(px(5.)).rounded_full().flex_shrink_0().bg(color))
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .font_medium()
                                    .text_color(fg)
                                    .child("Abliterated"),
                            ),
                    ),
            )
        })
}

fn filter_pill(
    id: String,
    label: impl Into<SharedString>,
    tip: &'static str,
    a11y: String,
    (accent, active): (Hsla, bool),
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Button {
    let inner = h_flex()
        .items_center()
        .gap(px(5.))
        .child(
            div()
                .w(px(11.))
                .h(px(5.))
                .rounded_full()
                .flex_shrink_0()
                .bg(accent),
        )
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(if active {
                    cx.theme().foreground
                } else {
                    cx.theme().muted_foreground
                })
                .child(label.into()),
        );
    Button::new(id)
        .xsmall()
        .ghost()
        .toggled(active)
        .min_h(px(24.))
        .active(|s| s.opacity(0.88))
        .rounded(px(7.))
        .border_1()
        .border_color(if active {
            accent.opacity(0.55)
        } else {
            cx.theme().border
        })
        .when(active, |b| b.bg(accent.opacity(0.14)))
        .accessibility_label(a11y)
        .tooltip(tip)
        .on_click(on_click)
        .child(inner)
}

pub(super) fn render_gallery_filter_bar<V: 'static>(
    ui: &CloudUiState,
    taxonomy: &EvaluatedPrivacyTaxonomy,
    dark: bool,
    (on_tag, on_style): (
        impl Fn(CloudPrivacyTag, &mut V, &mut Context<V>) + Clone + 'static,
        impl Fn(ModelStyleTag, &mut V, &mut Context<V>) + Clone + 'static,
    ),
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let privacy_row = UiSurface::row_wrap()
        .id("cloud-privacy-taxonomy-bar")
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .child(UiSurface::quiet("Privacy (any)", cx).mr_1())
        .children(taxonomy.tags.iter().map(|meta| {
            let (tag, active) = (meta.id, ui.selected_tags.contains(&meta.id));
            let accent = Hsla::from(rgb(tag_accent_hex(meta, dark)));
            let label = meta.label.clone();
            let tip = match tag {
                CloudPrivacyTag::AnonNet => "Anonymous network",
                CloudPrivacyTag::E2ee => "End-to-end encryption",
                CloudPrivacyTag::Attested => "Verified hardware",
                CloudPrivacyTag::Zdr => "Zero data retention",
                CloudPrivacyTag::Standard => "Standard privacy terms",
            };
            let on_tag = on_tag.clone();
            filter_pill(
                format!("taxonomy-tag-{tag:?}"),
                label.clone(),
                tip,
                format!("Filter by {label}"),
                (accent, active),
                cx.listener(move |this, _, _, cx| on_tag(tag, this, cx)),
                cx,
            )
        }));
    let style_row = UiSurface::row_wrap()
        .id("cloud-model-style-bar")
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .child(UiSurface::quiet("Models (any)", cx).mr_1())
        .children(ModelStyleTag::ALL.iter().copied().map(|style| {
            let active = ui.selected_model_styles.contains(&style);
            let accent = Hsla::from(rgb(style.accent_hex(dark)));
            let label = style.label();
            let tip = match style {
                ModelStyleTag::Normal => "Original models",
                ModelStyleTag::Abliterated => "Models with fewer refusals",
            };
            let on_style = on_style.clone();
            filter_pill(
                format!("model-style-tag-{style:?}"),
                label,
                tip,
                format!("Filter by {label} models"),
                (accent, active),
                cx.listener(move |this, _, _, cx| on_style(style, this, cx)),
                cx,
            )
        }));
    v_flex()
        .id("cloud-gallery-filters")
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .child(privacy_row)
        .child(style_row)
}
