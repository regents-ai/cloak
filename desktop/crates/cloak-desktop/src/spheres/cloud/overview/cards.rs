//! Provider gallery captions and privacy filters.

use super::{CloudProviderKey, CloudProviderSchema, CloudUiState, WorkspaceWindow, tag_accent_hex};
use cloak_core::provider_registry::{
    CloudPrivacyTag, EvaluatedPrivacyTaxonomy, EvaluatedProviderMode,
};
use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(super) fn provider_card_copy(
    schema: &CloudProviderSchema,
    ui: &CloudUiState,
    mode: Option<&EvaluatedProviderMode>,
    multi_mode_filtered: bool,
) -> (SharedString, Option<&'static str>, String) {
    let (desc, warn): (&'static str, Option<&'static str>) = match schema.key {
        CloudProviderKey::Zkapi => (
            "Unlinkable ZK ETH tickets over Tor",
            (!schema.platform_supported).then_some("Requires macOS Apple Silicon Sealed VM"),
        ),
        CloudProviderKey::Near => ("Hardware-attested TEE · E2EE v4", None),
        CloudProviderKey::Fireworks => ("Audited Serverless ZDR · Trail of Bits", None),
        CloudProviderKey::Dolphin => ("Lighthouse GPUs · OpenRouter ZDR fallback", None),
        CloudProviderKey::Phala => ("Hardware-attested TEE · ZDR", None),
        CloudProviderKey::Orbio => ("Attested Incognito TEE & Gateway", None),
        CloudProviderKey::OpenGradient => ("OHTTP relay & Base $OPG x402", None),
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
                "500+ models · Base USDC · :zdr"
            } else {
                "500+ models · Base USDC or key"
            },
            None,
        ),
        CloudProviderKey::Pearl => ("Prepaid USD · Global / EU", None),
        CloudProviderKey::Boundless => ("Base USDC · Tempo USDC.e · API key", None),
        CloudProviderKey::PrimeInference => ("Prime Hosted & Gateway · API key", None),
        CloudProviderKey::OpenRouter => (
            if ui.openrouter_require_zdr {
                "ZDR pinned · OAuth or API key"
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
        Some(m) if multi_mode_filtered => format!("Via {}", m.label).into(),
        _ => desc.into(),
    };
    let mut tip = schema.subtitle.to_owned();
    if let Some(note) = &schema.platform_note {
        tip.push('\n');
        tip.push_str(note);
    }
    if let Some(caveat) = mode.and_then(|m| m.caveat.as_deref()) {
        tip.push('\n');
        tip.push_str(caveat);
    }
    (line, warn, tip)
}

pub(super) fn render_card_type_dots(
    key: CloudProviderKey,
    mode: Option<&EvaluatedProviderMode>,
    taxonomy: &EvaluatedPrivacyTaxonomy,
    selected: &std::collections::BTreeSet<CloudPrivacyTag>,
    dark: bool,
    pinned: bool,
    cx: &mut Context<WorkspaceWindow>,
) -> Div {
    let tags: &[CloudPrivacyTag] = mode
        .filter(|m| !m.enforced_tags.is_empty())
        .map_or(&[CloudPrivacyTag::Standard], |m| m.enforced_tags.as_slice());
    let mode_note = mode.map(|m| format!(" ({})", m.label)).unwrap_or_default();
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
            color.a = if dimmed { 0.28 } else { 0.95 };
            let a11y = format!("{}{mode_note}", meta.label);
            let tip = format!("{a11y}: {}", meta.tooltip);
            Some(
                Button::new(format!("provider-tag-{}-{tag:?}", key.id()))
                    .ghost()
                    .xsmall()
                    .p_0()
                    .w(px(16.))
                    .h(px(14.))
                    .rounded(px(4.))
                    .accessibility_label(a11y)
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.update_cloud_ui(cx, |st| {
                            if !st.selected_tags.remove(&tag) {
                                st.selected_tags.insert(tag);
                            }
                        });
                    }))
                    .child(
                        div()
                            .w(px(12.))
                            .h(px(5.))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(color),
                    ),
            )
        }))
}
