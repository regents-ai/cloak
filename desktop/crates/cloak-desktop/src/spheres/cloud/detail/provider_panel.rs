use super::*;

impl WorkspaceWindow {
    pub(super) fn render_provider_specific_panel(
        &self,
        panel: ProviderPanel<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use CloudProviderKey as K;
        use CloudRow::{El, Info, Sw, Tor};
        let (ui, stamp, key) = (panel.ui, panel.stamp, panel.schema.key);
        let (group_id, specs) = match key {
            K::Near => return self.render_near_panel(panel, cx).into_any_element(),
            K::Venice => return self.render_venice_panel(panel, cx).into_any_element(),
            K::Pearl => return self.render_pearl_panel(panel, cx).into_any_element(),
            K::Malibu => return self.render_malibu_panel(panel, cx).into_any_element(),
            K::Blackthorn => return self.render_blackthorn_panel(panel, cx).into_any_element(),
            K::Antseed => {
                let Some(def) = panel.definition else {
                    return EmptyState::quiet_group(
                        "antseed-panel",
                        "Antseed route is unavailable in the bundled provider registry.",
                        cx,
                    )
                    .into_any_element();
                };
                let auth = match def.auth_type {
                    ProviderAuthType::None => "none",
                    ProviderAuthType::BearerApiKey => "bearerApiKey",
                    ProviderAuthType::Wallet => "wallet",
                    ProviderAuthType::KeyOrWallet => "keyOrWallet",
                    ProviderAuthType::ZkTicket => "zkTicket",
                    ProviderAuthType::OAuthPkceRotating => "oauthPkceRotating",
                };
                let (state_lbl, state_tone, state_sub) =
                    match ui.provider_health.get(&K::Antseed).filter(|r| r.stamp == stamp) {
                        Some(r) if r.ok => (
                            "Connected",
                            NoticeTone::LiveGreen,
                            format!("{} · {}", r.summary, def.base_url),
                        ),
                        Some(_) => (
                            "Not running",
                            NoticeTone::SecurityOrange,
                            "Local proxy was not reachable. Start Antseed in Work → Antseed."
                                .into(),
                        ),
                        None => (
                            "Not checked",
                            NoticeTone::Neutral,
                            "Start the local Antseed proxy in Work → Antseed, then check \
                             connection above."
                                .into(),
                        ),
                    };
                let details_text = format!(
                    "Proxy URL: {}\nRoute ID: {}\nAuth type: {auth}\nHeaders: x-antseed-peer, \
                     x-antseed-service\nPlaintext: {}",
                    def.base_url,
                    def.id,
                    plaintext_access_label(def.privacy_matrix.plaintext_access)
                );
                let controls = UiSurface::row_wrap()
                    .gap_1()
                    .child(StatusPill::label(state_lbl, state_tone, cx))
                    .child(Btn::v_win_act(
                        "antseed-open-work-setup",
                        "Set Up Antseed",
                        Btn::Secondary,
                        |this, w, cx| {
                            this.navigate_destination(
                                CloakDestination::work(WorkSubRoute::Antseed),
                                w,
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(Btn::v_ghost(
                        "antseed-toggle-details",
                        Format::pick(ui.antseed_details_open, "Hide Details", "Connection Details"),
                        cloud_action(|st| st.antseed_details_open = !st.antseed_details_open),
                        cx,
                    ));
                let bound = format!(
                    "{} · Self-custodial Base wallet managed in Work → Antseed.",
                    tor_support_label(def.tor_support)
                );
                let mut rows = vec![
                    El(Row::sub("Local Antseed proxy", state_sub, controls, cx)),
                    El(Row::kv_sub(
                        "Tor & settlement",
                        bound,
                        "Direct P2P only",
                        cx,
                    )),
                ];
                if ui.antseed_details_open {
                    let copy_text = details_text.clone();
                    let copy_btn = Btn::view(
                        "antseed-copy-details",
                        "Copy Details",
                        Btn::Ghost,
                        self.session.read(cx).locked || self.is_any_break_ui_active(cx),
                        move |this, cx| {
                            if !this.session.read(cx).locked && !this.is_any_break_ui_active(cx) {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_text.clone(),
                                ));
                            }
                        },
                        cx,
                    );
                    rows.push(El(Row::selectable(
                        format!("antseed-endpoint-{}", def.id),
                        "Connection details",
                        details_text,
                        true,
                        copy_btn,
                        cx,
                    )));
                }
                ("antseed-panel", rows)
            }
            K::Chutes => {
                let row = self.cloud_sw(
                    "chutes-e2ee-switch",
                    "Require Attested ML-KEM-768 E2EE",
                    "Standard HTTPS is the default. Selecting a TEE model over HTTPS does not add client-side E2EE.",
                    ui.chutes_e2ee_enabled,
                    |st, v| {
                        st.chutes_e2ee_enabled = v;
                        st.refresh_generation = st.refresh_generation.saturating_add(1);
                    },
                    cx,
                );
                return UiSurface::col()
                    .when(ui.chutes_e2ee_enabled, |el| {
                        el.child(PostureBanner::note(
                            NoticeTone::SecurityOrange,
                            "Attested ML-KEM-768 E2EE blocks requests until wired",
                            "Live ML-KEM-768 E2EE negotiation is not yet active; Cloak stops \
                             Chutes requests instead of silently downgrading to HTTPS.",
                            cx,
                        ))
                    })
                    .child(UiSurface::group_rows("chutes-panel", [row], cx))
                    .into_any_element();
            }
            K::Zkapi => return self.render_zkapi_panel(panel, cx),
            K::Fireworks => return self.render_fireworks_panel(ui, cx),
            K::Lutheos => return self.render_lutheos_panel(cx),
            K::Morph => return self.render_morph_panel(cx),
            K::Fluence | K::OffRouter | K::Phala | K::DeepInfra | K::AkashMl | K::Dolphin => {
                let (gid, title, sub, val) = match key {
                    K::Fluence => (
                        "fluence-panel",
                        "Zero retention",
                        "Fluence enforces this for every request. Your key’s fallback settings still apply.",
                        "Required",
                    ),
                    K::OffRouter => (
                        "offrouter-panel",
                        "Message privacy",
                        "OffRouter can read your messages. Retention varies by host.",
                        "Prepaid key",
                    ),
                    K::Phala => (
                        "phala-panel",
                        "Attested Gateway & Signed Per-Reply Receipts",
                        "Check the signed receipt for each reply. The provider sets retention terms.",
                        "Verify per reply",
                    ),
                    K::DeepInfra => (
                        "deepinfra-panel",
                        "DeepInfra API",
                        "Direct hosted models document ZDR with exceptions; third-party models are \
                         excluded and not filtered automatically.",
                        "Account key",
                    ),
                    K::Dolphin => (
                        "dolphin-panel",
                        "Dolphin Lighthouse Pool",
                        "Decentralized GPU pool with server-side logprobs checks; hardware faults \
                         fall back to OpenRouter ZDR. Create keys and credits at app.dphn.ai.",
                        "Prepaid USD",
                    ),
                    _ => (
                        "akashml-panel",
                        "AkashML Managed Credits",
                        "Transient inputs carry up to a 30-day error-log retention exception \
                         (not strict ZDR). No AKT wallet required.",
                        "Account credits",
                    ),
                };
                (gid, vec![Info(title, sub, val)])
            }
            K::Boundless => match ui.boundless_method {
                BoundlessRailKind::BaseX402 if panel.schema.platform_supported => {
                    return self.render_boundless_panel(cx);
                }
                BoundlessRailKind::BaseX402 => (
                    "boundless-base",
                    vec![Info("Base", "Payments are unavailable on this platform.", "USDC")],
                ),
                BoundlessRailKind::Tempo => return self.render_boundless_tempo_extras(panel, cx),
                BoundlessRailKind::ApiKey => return self.render_boundless_api_key_panel(cx),
            },
            K::Orbio => (
                "orbio-panel",
                vec![
                    El(self.cloud_ch(
                        "Active Orbio route",
                        "Incognito uses an attested server. Gateway hosts can read your prompts.",
                        (
                            "orbio-mode",
                            &[(OrbioModeTab::Incognito, "Incognito TEE"), (OrbioModeTab::Gateway, "Gateway")],
                            ui.orbio_mode,
                        ),
                        |st, m| st.orbio_mode = m,
                        cx,
                    )),
                    Tor("orbio-tor-switch", "Route Orbio over Tor", ui.orbio_tor, |st, v| st.orbio_tor = v),
                ],
            ),
            K::OpenGradient => (
                "og-panel",
                vec![
                    El(self.cloud_ch(
                        "OpenGradient route mode",
                        "OHTTP oblivious relay vs Base $OPG Permit2 x402 (commercial upstreams receive plaintext).",
                        (
                            "og-mode",
                            &[(OpenGradientTab::PrivateOhttp, "Private (OHTTP)"), (OpenGradientTab::VerifiedX402, "Verified ($OPG x402)")],
                            ui.og_mode,
                        ),
                        |st, m| st.og_mode = m,
                        cx,
                    )),
                    Sw(
                        "og-private-settlement-switch",
                        "PRIVATE settlement mode (default)",
                        "Avoids posting prompt/output hashes on-chain while verifying registry RSA-PSS signatures.",
                        ui.og_settlement_private,
                        |st, v| st.og_settlement_private = v,
                    ),
                ],
            ),
            K::Surplus => (
                "surplus-panel",
                vec![
                    Sw(
                        "surplus-zdr-switch",
                        "Strict Zero Retention (:zdr)",
                        "Checks model-specific ZDR before sending on /zdr and stops instead of falling back to standard.",
                        ui.surplus_require_zdr,
                        |st, v| st.surplus_require_zdr = v,
                    ),
                    El(self.token_tor_switch_row("surplus-token-tor-switch", panel, cx)),
                    El(Row::kv_sub(
                        "Base USDC Permit2 approval cap",
                        "Bounded Permit2 allowance; never grants unlimited ERC-20 approval.",
                        Format::usd_micros(ui.surplus_permit2_cap_micro_usd),
                        cx,
                    )),
                ],
            ),
            K::PrimeInference => (
                "prime-panel",
                vec![
                    Sw(
                        "prime-gateway-switch",
                        "Show Prime Gateway third-party models",
                        "Prime Hosted runs directly on Prime; Prime Gateway routes to third-party hosts.",
                        ui.prime_show_gateway,
                        |st, v| st.prime_show_gateway = v,
                    ),
                    Tor("prime-tor-switch", "Route Prime Inference over Tor", ui.prime_tor, |st, v| st.prime_tor = v),
                    Info(
                        "Optional team header & local spend cap",
                        "Supports x-prime-team-id. Cloak spend cap applies locally only.",
                        "Cloak-side cap only",
                    ),
                ],
            ),
            K::Gray => {
                let mut r = vec![
                    Info(
                        "Chat routing",
                        Format::pick(ui.gray_trusted_hosts, "Trusted hosts only", "Open market"),
                        ui.gray_routing_mode.as_str(),
                    ),
                    El(Row::kv(
                        "Relay changes",
                        None,
                        Format::pick(ui.gray_exclude_relay_changes, "Excluded", "Allowed"),
                        cx,
                    )),
                    Info(
                        "Connection",
                        "Applies to Gray.ai checks and chat.",
                        Format::pick(ui.gray_via_tor, "Tor required", "Direct HTTPS"),
                    ),
                    Info(
                        "Receipt IDs",
                        "For independent verification, use gray-lane-verify within 30 days.",
                        "Unverified by Cloak",
                    ),
                ];
                if let Some(pin) = ui
                    .gray_pin_ref
                    .as_deref()
                    .filter(|p| cloak_core::is_valid_gray_ref_hex(p))
                {
                    r.push(El(readout_row(
                        "gray-route-pin",
                        "Pinned provider or supplier",
                        pin.trim(),
                        "Only this route",
                        cx,
                    )));
                }
                ("gray-panel", r)
            }
            K::OpenRouter => return self.render_openrouter_panel(panel, cx),
            K::Engy => (
                "engy-panel",
                vec![
                    Sw(
                        "engy-zdr-switch",
                        "Require Certified ZDR (strict HTTP 503)",
                        "Sends provider.zdr=true and stops with HTTP 503 if unavailable. TOPLOC checks math, not hardware privacy.",
                        ui.engy_require_zdr,
                        |st, v| st.engy_require_zdr = v,
                    ),
                    El(self.cloud_ch(
                        "Region header (x-engy-region)",
                        "Pin worker region explicitly.",
                        ("engy-reg", &[("auto", "auto"), ("eu", "eu"), ("us", "us")], ui.engy_region),
                        |st, r| st.engy_region = r,
                        cx,
                    )),
                ],
            ),
        };
        let mut rows = self.build_cloud_rows(panel, specs, cx);
        if key == K::Orbio {
            self.append_oauth_rows(&mut rows, panel, cx);
        }
        UiSurface::group_rows(group_id, rows, cx).into_any_element()
    }
}
