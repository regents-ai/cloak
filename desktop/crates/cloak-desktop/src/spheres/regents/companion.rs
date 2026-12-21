//! Regents Account (OAuth PKCE + Techtree deliveries), Regents Agents (SIWA) modal,
//! and Phone Companion (`cloak-handoff` sidecar + shared `shared_integration` QR widget).

use std::sync::Arc;

use cloak_ui_kit::{
    Btn, ConfirmSheet, CopySecretButton, FormPageBuilder, Format, NoticeTone, PostureBanner,
    QrMatrix, Row, UiSurface,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{format_countdown_secs, qr_detail_row};
use crate::state::{AppSession, CloakSphere};

use super::schema::{
    CLOAK_HANDOFF_BONJOUR_SERVICE, CLOAK_HANDOFF_CAPABILITIES, CLOAK_HANDOFF_DEFAULT_PORT,
    PkceDeviceLinkState, regents_online_allowed,
};
use super::state::{GuardianStatus, RegentsWorkbenchView};

impl RegentsWorkbenchView {
    fn copy_qr_row(
        qr: (impl Into<ElementId>, Option<Arc<QrMatrix>>, f32),
        title: &'static str,
        url: &str,
        (id, label, notice): (impl Into<ElementId>, &'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copy = CopySecretButton::view_plain(
            id,
            label,
            url.to_owned(),
            false,
            move |this, cx| {
                this.status_notice = Some(notice.into());
                cx.notify();
            },
            cx,
        );
        qr_detail_row(qr, title, None, Some(url), copy, cx).into_any_element()
    }

    pub(crate) fn render_regents_account_card(
        &self,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let allowed = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let now = chrono::Utc::now().timestamp();
        let connected = matches!(self.account_state, PkceDeviceLinkState::Connected { .. });
        let network_blocked = !allowed || sess.locked || self.regents_via_tor;
        let orders_disabled = network_blocked || self.orders_slot.busy;
        let sync_orders = |id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            Btn::view(
                id,
                Format::pick(self.orders_slot.busy, "Syncing…", label),
                Btn::Ghost,
                orders_disabled || !connected,
                Self::refresh_techtree_orders,
                cx,
            )
        };
        let mut acct_rows = vec![Row::switch(
            "Route Regents lookups & SIWA over Tor",
            "Optional Tor circuit for regents.sh public reads & SIWA RFC 9421 checks. \
             While on, direct-HTTPS Regents Account / Techtree order sync is blocked (zero clearnet bypass).",
            ("regents-tor-switch", self.regents_via_tor, sess.locked),
            cx.listener(|this, enabled: &bool, _, cx| {
                if !this.service.snapshot().is_ok_and(|s| !s.locked) {
                    return;
                }
                this.regents_via_tor = *enabled;
                this.invalidate_in_flight();
                this.siwa_slot.cancel();
                if *enabled {
                    this.cancel_account_and_order_ops_for_tor();
                }
                cx.notify();
            }),
            cx,
        )];
        match &self.account_state {
            PkceDeviceLinkState::Disconnected => acct_rows.push(Row::view_action(
                "Link Regents Account",
                "Not connected · Single-use RFC 7636 PKCE S256 + Ed25519 device link",
                (
                    "regents-start-pkce",
                    Format::pick(
                        self.account_slot.busy,
                        "Starting Link…",
                        "Connect Regents Account…",
                    ),
                    Btn::Primary,
                    network_blocked || self.account_slot.busy,
                ),
                Self::start_pkce_device_link,
                cx,
            )),
            PkceDeviceLinkState::Pending {
                link_id,
                short_code,
                qr_url,
                expires_at_unix,
                poll_interval_secs,
            } => {
                let rem = expires_at_unix - now;
                let sub = if rem > 0 {
                    format!(
                        "Code {short_code} · Link {} · Expires in {} · Polling every {poll_interval_secs}s",
                        Format::middle_truncate(link_id, 18),
                        format_countdown_secs(rem),
                    )
                } else {
                    "PKCE challenge expired — cancel and start a fresh link.".into()
                };
                let (reviewed_id, reviewed_url) = (link_id.clone(), qr_url.clone());
                let open = Btn::view(
                    "regents-open-pkce-url",
                    "Open in Browser",
                    Btn::Primary,
                    network_blocked || self.account_slot.busy || rem <= 0,
                    move |this, cx| {
                        if let PkceDeviceLinkState::Pending {
                            link_id,
                            qr_url,
                            expires_at_unix,
                            ..
                        } = &this.account_state
                            && link_id == &reviewed_id
                            && qr_url == &reviewed_url
                            && chrono::Utc::now().timestamp() < *expires_at_unix
                            && !this.account_slot.busy
                            && !this.regents_via_tor
                            && super::browser_session_allowed(&this.service)
                        {
                            cx.open_url(qr_url);
                        }
                        cx.notify();
                    },
                    cx,
                );
                let cancel = Btn::v_ghost(
                    "regents-cancel-pkce",
                    "Cancel",
                    Self::cancel_pkce_device_link,
                    cx,
                );
                acct_rows.push(Row::sub(
                    format!("Approve Regents Link ({short_code})"),
                    sub,
                    Btn::pair(open, cancel),
                    cx,
                ));
                if rem > 0 {
                    acct_rows.push(Self::copy_qr_row(
                        ("regents-pkce-qr-card", self.pkce_qr_matrix.clone(), 148.0),
                        "Scan with Regents Mobile or open in browser",
                        qr_url,
                        (
                            "regents-copy-pkce-url",
                            "Copy Link",
                            "Copied PKCE device link to clipboard.",
                        ),
                        cx,
                    ));
                }
            }
            PkceDeviceLinkState::Connected {
                device_id,
                account_label,
                linked_wallet_count,
                linked_device_count,
                ..
            } => acct_rows.push(Row::sub(
                format!("Connected: {account_label}"),
                format!(
                    "Device {} · {} · {} (read-only)",
                    Format::middle_truncate(device_id, 18),
                    Format::plural(*linked_device_count, "device", "devices"),
                    Format::plural(*linked_wallet_count, "linked wallet", "linked wallets"),
                ),
                Btn::pair(
                    sync_orders("regents-refresh-orders-acct", "Refresh Orders", cx),
                    Btn::view(
                        "regents-disconnect-acct",
                        Format::pick(self.account_slot.busy, "Disconnecting…", "Disconnect"),
                        Btn::Danger,
                        sess.locked || self.account_slot.busy,
                        Self::disconnect_regents_account,
                        cx,
                    ),
                ),
                cx,
            )),
        }

        let mut order_rows = vec![Row::sub(
            "Techtree Skill & Environment Uplift Orders",
            "Live authenticated orders from regents.sh with verified SHA-256 .tar.gz downloads.",
            Btn::pair(
                UiSurface::quiet(
                    Format::plural(self.techtree_orders.len(), "order", "orders"),
                    cx,
                ),
                sync_orders("regents-refresh-orders", "Sync Live Orders", cx),
            ),
            cx,
        )];
        for order in &self.techtree_orders {
            let mut sub = format!("{} · {}", order.payment_rail, order.verdict);
            if let (Some(path), Some(sha)) = (&order.verified_saved_path, &order.package_sha256) {
                sub.push_str(&format!(
                    " · Verified {sha:.10}… -> {}",
                    Format::middle_truncate(path, 34)
                ));
            }
            let right = if order.package_ready {
                let oid = order.id.clone();
                Btn::v_primary(
                    format!("tt-download-{oid}"),
                    Format::pick(self.orders_slot.busy, "Downloading…", "Download & Verify"),
                    orders_disabled,
                    move |this, cx| this.verify_and_download_techtree_order(&oid, cx),
                    cx,
                )
                .into_any_element()
            } else {
                UiSurface::quiet(order.verdict.clone(), cx).into_any_element()
            };
            order_rows.push(Row::sub(order.title.clone(), sub, right, cx));
        }

        FormPageBuilder::new("regents-account-card")
            .gap(8.)
            .when(!allowed, |b| {
                b.banner(
                    NoticeTone::SecurityOrange,
                    "Regents Account network sync paused by global privacy mode",
                    Some(
                        "Switch global Settings to Cloud allowed (with Offline Session off) \
                         to link an account or download Techtree packages."
                            .into(),
                    ),
                    cx,
                )
            })
            .section_sub(
                "regents-acct-group",
                "Regents Account & Techtree Deliveries",
                "OAuth PKCE device link across web and Regents Mobile. Local AI, Library, \
                 Anonymous Cloud, and local wallets need no account.",
                cx,
            )
            .rows(acct_rows)
            .bare_section("regents-techtree-orders", cx)
            .rows(order_rows)
            .finish(cx)
    }

    fn build_companion_status_rows(
        &self,
        sess: &AppSession,
        online: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let comp = &self.companion;
        let data = &comp.data;
        let has_bin = comp.available;
        let local_only = !online || !has_bin;
        let persisted = if local_only {
            comp.bridge.has_local_pairing_files()
        } else {
            !comp.bridge.has_peer() && comp.bridge.has_persisted_pairing()
        };
        let unpair_disabled = sess.locked || comp.busy.is_some();
        let can_pair = !local_only && !unpair_disabled;
        let invite = data
            .invite
            .as_ref()
            .map(|inv| (inv, inv.expires_at_unix - now));
        let invite_btn = |id, label, kind, cx: &mut Context<Self>| {
            Btn::view(
                id,
                label,
                kind,
                !can_pair,
                Self::start_companion_pairing_invite,
                cx,
            )
        };
        let labeled = |row: Div, id: &'static str, role, label: String| {
            row.id(id).role(role).aria_label(label).test_support()
        };
        let title = match (comp.busy, &data.pending_device, &data.paired_device) {
            (Some(busy), ..) => busy.to_owned(),
            _ if local_only && persisted => "Phone Companion data saved on this computer".into(),
            _ if !has_bin => "Phone Companion unavailable".into(),
            (_, Some(pending), _) => format!("Pairing request waiting: {pending}"),
            _ if !data.devices.is_empty() => format!(
                "Paired ({})",
                Format::plural(data.devices.len(), "device", "devices")
            ),
            (_, _, Some(device)) => format!("Paired: {device}"),
            _ if invite.is_some_and(|(_, rem)| rem > 0) => {
                "Waiting for your phone to scan the QR code".into()
            }
            _ if persisted => "Saved phone pairing on disk (click Refresh to connect)".into(),
            _ => "Ready to pair (no phone paired yet)".into(),
        };
        let sub = if !has_bin {
            "Install a signed copy of Cloak that includes Phone Companion.".to_owned()
        } else if !online {
            "Paused by Local only, Anonymous cloud, or Offline Session (sidecar stopped)."
                .to_owned()
        } else {
            format!(
                "Fingerprint {} · LAN {} · Failover {} · {}",
                data.fingerprint.as_deref().unwrap_or("pending"),
                data.lan_origin.as_deref().unwrap_or("detecting on check"),
                data.tailscale_origin.as_deref().unwrap_or("none"),
                Format::end_truncate(CLOAK_HANDOFF_CAPABILITIES, 42)
            )
        };
        let actions = Btn::pair(
            Btn::view(
                "phone-refresh-status",
                "Refresh",
                Btn::Ghost,
                !can_pair,
                |t, cx| t.refresh_companion_status(false, cx),
                cx,
            ),
            invite_btn(
                "phone-create-qr",
                Format::pick(invite.is_some(), "Regenerate QR", "Prepare 5m QR"),
                Btn::Primary,
                cx,
            ),
        )
        .gap_1();
        let mut rows = vec![
            labeled(
                Row::custom(title.clone(), Some(sub.clone().into()), actions, cx),
                "phone-status",
                Role::Status,
                title,
            )
            .aria_description(sub)
            .into_any_element(),
        ];
        if let Some(err) = &comp.error {
            rows.push(
                labeled(
                    PostureBanner::new(NoticeTone::ErrorRed, "Phone Companion Error")
                        .body(err.clone())
                        .render(cx),
                    "phone-error",
                    Role::Status,
                    err.clone(),
                )
                .into_any_element(),
            );
        }
        if let Some((inv, rem)) = invite {
            let expired = rem <= 0;
            let (id, kind) = if expired {
                ("phone-regen-expired-qr", Btn::Primary)
            } else {
                ("phone-regen-qr", Btn::Ghost)
            };
            let regen = invite_btn(id, "Regenerate", kind, cx);
            let cancel = Btn::v_ghost(
                "phone-clear-qr",
                "Cancel",
                Self::cancel_companion_invite,
                cx,
            );
            if expired {
                rows.push(Row::sub(
                    "Pairing QR Expired",
                    "This 5-minute pairing invitation expired. Generate a fresh QR to pair your phone.",
                    Btn::pair(regen, cancel),
                    cx,
                ));
            } else {
                let pin = inv
                    .spki_pin
                    .as_deref()
                    .map(|p| format!(" · TLS pin {p:.12}…"))
                    .unwrap_or_default();
                let addr = inv
                    .lan_origin
                    .as_deref()
                    .or(inv.tailscale_origin.as_deref())
                    .unwrap_or("LAN");
                let copy = CopySecretButton::ephemeral(
                    "phone-copy-qr-link",
                    "Copy Pairing Link",
                    false,
                    !can_pair,
                    cx.listener(|this, _, _, cx| this.copy_companion_invite_url(cx)),
                );
                let heading = format!("Pairing QR · Expires in {}", format_countdown_secs(rem));
                let panel = qr_detail_row(
                    ("phone-companion-qr-canvas", inv.qr_matrix.clone(), 196.0),
                    heading.clone(),
                    Some(format!("{addr}{pin} · Single-use invitation").into()),
                    Some(&inv.url),
                    Btn::pair(copy, regen).gap_1().child(cancel),
                    cx,
                );
                rows.push(
                    labeled(panel, "phone-companion-qr-panel", Role::Group, heading)
                        .py_2p5()
                        .into_any_element(),
                );
            }
        }
        if let Some(pending) = &data.pending_device {
            let req = data.pending_request_id.as_deref();
            let disabled = !can_pair || req.is_none();
            rows.push(Row::sub(
                format!("Pending Phone Request: {pending}"),
                format!(
                    "Request ID {} · Verify device name matches your phone before allowing.",
                    Format::middle_truncate(req.unwrap_or("pending"), 18)
                ),
                Btn::pair(
                    Btn::view(
                        "phone-approve-pending",
                        "Allow",
                        Btn::Primary,
                        disabled,
                        |t, cx| t.resolve_pending_companion_device(true, cx),
                        cx,
                    ),
                    Btn::view(
                        "phone-deny-pending",
                        "Deny",
                        Btn::Ghost,
                        disabled,
                        |t, cx| t.resolve_pending_companion_device(false, cx),
                        cx,
                    ),
                ),
                cx,
            ));
        }
        for (items, approval) in [(&data.approvals, true), (&data.inbox, false)] {
            let (pfx, lbl, detail) = if approval {
                (
                    "phone-cancel",
                    "Cancel Request",
                    "Waiting for phone approval",
                )
            } else {
                ("phone-dismiss", "Dismiss", "Received from phone")
            };
            for item in items {
                let id = item.id.clone();
                let act = Btn::view(
                    format!("{pfx}-{id}"),
                    lbl,
                    Btn::Ghost,
                    !can_pair,
                    move |t, cx| t.dismiss_companion_item(&id, approval, cx),
                    cx,
                )
                .accessibility_label(format!("{lbl} · {}", item.title));
                rows.push(Row::sub(item.title.clone(), detail, act, cx));
            }
        }
        for dev in &data.devices {
            let did = dev.id.clone();
            let caps = if dev.capabilities.is_empty() {
                "standard".into()
            } else {
                Format::end_truncate(&dev.capabilities.join(", "), 44)
            };
            let kind = Format::pick(dev.device_kind.is_empty(), "phone", &dev.device_kind);
            rows.push(Row::view_action(
                format!("{} ({kind})", dev.name),
                format!(
                    "ID {} · {caps} · key={}",
                    Format::middle_truncate(&dev.id, 16),
                    Format::pick(dev.has_public_key, "pinned", "token")
                ),
                (
                    format!("phone-unpair-{did:.8}"),
                    "Unpair",
                    Btn::Ghost,
                    !can_pair,
                ),
                move |t, cx| t.unpair_companion_device(Some(did.clone()), cx),
                cx,
            ));
        }
        if if data.devices.is_empty() {
            data.paired_device.is_some() || persisted
        } else {
            local_only
        } {
            let scope = Format::pick(
                local_only,
                "Remove all phone pairings and connection settings from this computer. Reconnect to unpair one phone.",
                "Disconnect all paired phones.",
            );
            let unpair = Btn::view(
                "phone-unpair-all",
                "Unpair",
                Btn::Ghost,
                unpair_disabled,
                |t, cx| t.unpair_companion_device(None, cx),
                cx,
            );
            rows.push(Row::sub("Unpair All", scope, unpair.tooltip(scope), cx));
        }
        let backup_status = match data.guardian {
            GuardianStatus::Unknown if can_pair => {
                "Refresh to check for a staged backup. This build can’t create a new one."
            }
            GuardianStatus::Unknown => "This desktop build can’t create Guardian Vault backups.",
            GuardianStatus::Empty => "No backup is staged. This build can’t create a new one.",
            GuardianStatus::Staged => {
                "A backup is staged in Phone Companion. This build can’t create a new one."
            }
            GuardianStatus::ConfirmClear => {
                "Clear the staged backup from Phone Companion? Your local vault and pairings stay intact."
            }
        };
        let g_acts = if data.guardian == GuardianStatus::ConfirmClear {
            Btn::pair(
                Btn::view(
                    "phone-guardian-clear-confirm",
                    "Clear Staged Backup",
                    Btn::Danger,
                    !can_pair,
                    Self::clear_guardian_copy,
                    cx,
                ),
                Btn::v_ghost(
                    "phone-guardian-clear-cancel",
                    "Cancel",
                    |t, cx| {
                        t.companion.cancel_guardian_clear();
                        cx.notify();
                    },
                    cx,
                ),
            )
        } else {
            UiSurface::row_wrap()
                .child(
                    Btn::of(
                        "phone-guardian-open",
                        "Stage Backup…",
                        Btn::Ghost,
                        true,
                        |_, _, _| {},
                    )
                    .tooltip(backup_status),
                )
                .when(data.guardian == GuardianStatus::Staged, |row| {
                    row.child(Btn::view(
                        "phone-guardian-clear",
                        "Clear Staged Backup…",
                        Btn::Ghost,
                        !can_pair,
                        |t, cx| {
                            if t.companion.data.guardian == GuardianStatus::Staged {
                                t.companion.data.guardian = GuardianStatus::ConfirmClear;
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                })
        };
        rows.push(
            labeled(
                Row::custom("Guardian Vault", Some(backup_status.into()), g_acts, cx),
                "phone-guardian-status",
                Role::Status,
                "Guardian Vault".into(),
            )
            .aria_description(backup_status)
            .into_any_element(),
        );
        rows.push(Row::kv_sub(
            "Cloak Mesh Peers (Pinned TLS SPKI + Ed25519)",
            "Remote GPU hosts pinned via 64-hex SPKI SHA-256 and Ed25519 public key.",
            Format::plural(self.mesh_peers.len(), "mesh peer", "mesh peers"),
            cx,
        ));
        for peer in &self.mesh_peers {
            let pid = peer.id.clone();
            let state = Format::pick(
                !online,
                "Paused",
                Format::pick(peer.enabled, "Ready", "Disabled"),
            );
            rows.push(Row::view_action(
                format!("{} ({})", peer.name, peer.id),
                format!(
                    "{} · spki:{}… · ed25519:{}… · {state}",
                    peer.base_url,
                    &peer.spki_sha256_pin[..12.min(peer.spki_sha256_pin.len())],
                    &peer.ed25519_pubkey_hex[..12.min(peer.ed25519_pubkey_hex.len())]
                ),
                (
                    format!("mesh-unpair-{pid}"),
                    "Remove",
                    Btn::Ghost,
                    sess.locked,
                ),
                move |t, cx| t.unpair_mesh_peer(&pid, cx),
                cx,
            ));
        }
        rows
    }

    pub(crate) fn render_phone_companion_card(
        &self,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let comp_rows =
            self.build_companion_status_rows(sess, online, chrono::Utc::now().timestamp(), cx);
        let aztec = self.service.aztec_companion_summary();
        let aztec_sub = format!(
            "Network {} · Tor {} · {} · Cryptographic zkTLS verifier active (zero mock bypasses)",
            aztec.network,
            aztec.tor_posture,
            Format::plural(aztec.pending_handoff_count, "active handoff", "active handoffs"),
        );
        let aztec_badge = if aztec.revolut_rail_enabled {
            "Active"
        } else if aztec.status == "pack_pending" {
            "Install Pack"
        } else {
            aztec.status.as_str()
        };
        let open_aztec = Btn::act(
            "regents-open-aztec-zktls",
            format!("Open Private → Aztec ({aztec_badge})"),
            Btn::Ghost,
            cx.listener(|t, _, w, cx| {
                t.open_sphere(CloakSphere::PrivateFunds, w, cx);
            }),
        );
        FormPageBuilder::new("regents-phone-companion-card")
            .gap(8.)
            .section_sub(
                "phone-companion-status-group",
                "Phone Companion (cloak-handoff)",
                format!(
                    "Bonjour {CLOAK_HANDOFF_BONJOUR_SERVICE} (port {CLOAK_HANDOFF_DEFAULT_PORT}) \
                     · iOS (29229ad8) & Android (75f398ec)."
                ),
                cx,
            )
            .rows(comp_rows)
            .bare_section("aztec-zktls-queue-group", cx)
            .row(Row::new("aztec-zktls Revolut Handoff").subtitle(aztec_sub).trailing(open_aztec).render(cx))
            .finish(cx)
    }

    pub(crate) fn render_agents_modal(
        &self,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let has_code = self
            .inputs
            .siwa_code
            .as_ref()
            .is_some_and(|i| !i.read(cx).value().trim().is_empty());
        let selected = self
            .selected_siwa_id
            .as_deref()
            .and_then(|id| self.siwa_agents.iter().find(|a| a.agent_id == id));
        let busy = self.siwa_slot.busy;
        let links = [
            (
                "agents-open-incognito",
                "Open Cloak Incognito",
                CloakSphere::Apps,
            ),
            (
                "agents-open-private-funds",
                "Open Private Funds",
                CloakSphere::PrivateFunds,
            ),
        ];
        ConfirmSheet::modal(
            "regents-agents-modal",
            "Regents Agents (SIWA)",
            Some("Create local identities offline or pair with your Regents account.".into()),
            "agents-modal-done",
            cx.listener(|this, _, w, cx| {
                this.close_agents_modal(w, cx);
                cx.notify();
            }),
            cx,
        )
        .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
        .child(if self.siwa_agents.is_empty() {
            UiSurface::quiet("No local SIWA identities found in this profile yet.", cx)
                .into_any_element()
        } else {
            UiSurface::row_wrap()
                .w_full()
                .children(self.siwa_agents.iter().map(|agent| {
                    let aid = agent.agent_id.clone();
                    let mut lbl = Format::end_truncate(&agent.name, 32);
                    if agent.paired {
                        lbl.push_str(" · Paired");
                    }
                    Btn::v_choice(
                        format!("siwa-select-{aid}"),
                        lbl,
                        self.selected_siwa_id.as_ref() == Some(&aid),
                        move |this, cx| {
                            this.selected_siwa_id = Some(aid.clone());
                            cx.notify();
                        },
                        cx,
                    )
                }))
                .into_any_element()
        })
        .when_some(selected, |el, agent| {
            el.child(
                UiSurface::outlined_card("siwa-selected-agent-panel", cx)
                    .p_2p5()
                    .gap_1()
                    .child(UiSurface::heading_xs(format!(
                        "{} · {} · {}",
                        agent.name,
                        agent.status,
                        Format::pick(agent.paired, "Pairing recorded", "On this device")
                    )))
                    .child(UiSurface::quiet(
                        format!(
                            "{} · {}",
                            Format::middle_truncate(&agent.address, 18),
                            agent.active_grants_summary
                        ),
                        cx,
                    ))
                    .child(Btn::view(
                        "siwa-check-status-btn",
                        Format::pick(busy, "Checking…", "Check Remote SIWA Status"),
                        Btn::Ghost,
                        !online || sess.locked || busy,
                        Self::check_selected_siwa_status,
                        cx,
                    )),
            )
        })
        .child(UiSurface::input_bar(
            "siwa-agent-name-input",
            self.inputs.siwa_name.as_ref(),
            Btn::of(
                "siwa-create-agent-btn",
                Format::pick(busy, "Working…", "Create Local Agent"),
                Btn::Ghost,
                sess.locked || busy,
                cx.listener(|t, _, w, cx| t.create_local_siwa_agent(w, cx)),
            ),
        ))
        .child(UiSurface::input_bar(
            "siwa-pair-code-input",
            self.inputs.siwa_code.as_ref(),
            Btn::of(
                "siwa-pair-agent-btn",
                Format::pick(busy, "Pairing…", "Pair Agent"),
                Btn::Primary,
                !online || sess.locked || !has_code || selected.is_none() || busy,
                cx.listener(|t, _, w, cx| t.pair_selected_siwa_agent(w, cx)),
            ),
        ))
        .child(
            UiSurface::row_wrap().children(links.map(|(id, lbl, sphere)| {
                Btn::act(
                    id,
                    lbl,
                    Btn::Ghost,
                    cx.listener(move |t, _, w, cx| {
                        t.close_agents_modal(w, cx);
                        t.open_sphere(sphere, w, cx);
                    }),
                )
            })),
        )
    }
}
