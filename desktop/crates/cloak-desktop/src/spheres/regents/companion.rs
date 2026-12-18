//! Regents Account (OAuth PKCE + Techtree deliveries), Regents Agents (SIWA) modal,
//! and Phone Companion (`cloak-handoff` sidecar + shared `cloak-ui-kit` QR widget
//! + `aztec-zktls` Revolut handoff queue).

use super::schema::{
    AZTEC_PREVIEW_STUB_ENABLED, AztecHandoffQRCodec, AztecZkTlsStatus,
    CLOAK_HANDOFF_BONJOUR_SERVICE, CLOAK_HANDOFF_DEFAULT_PORT, PkceDeviceLinkState,
    regents_online_allowed,
};
use super::state::{GuardianStatus, RegentsWorkbenchView};
use crate::router::cloud_settings_anchor;
use crate::state::{AppSession, CloakSphere};
use cloak_core::security_profile::SecurityProfile;
use cloak_platform::chrome::{AppsSubRoute, CloakDestination};
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, QrMatrix, act_btn, adaptive_row, banner, btn, btn_pair, col,
    end_truncate, grouped_rows, human_plural, input_bar, kv_sub, middle_truncate, modal_frame,
    muted_card_box, pick, qr_code_card, quiet_value, row_sub, row_wrap, section_heading_xs,
    section_sub, switch_row, v_btn, v_choice, v_ghost, v_primary, v_row_btn,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

fn format_countdown_secs(rem: i64) -> String {
    let seconds = rem.max(0);
    format!("{}m {:02}s", seconds / 60, seconds % 60)
}

fn qr_detail_row(
    (id, matrix, size): (impl Into<ElementId>, Option<Arc<QrMatrix>>, f32),
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    url: &str,
    actions: impl IntoElement,
    cx: &App,
) -> Div {
    h_flex()
        .px_3()
        .py_2()
        .gap_3()
        .flex_wrap()
        .child(qr_code_card(id, matrix, size, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(160.))
                .gap_1p5()
                .child(section_heading_xs(title))
                .when_some(detail, |col, note| col.child(quiet_value(note, cx)))
                .child(quiet_value(middle_truncate(url, 56), cx))
                .child(actions),
        )
}

impl RegentsWorkbenchView {
    fn copy_qr_row(
        qr: (impl Into<ElementId>, Option<Arc<QrMatrix>>, f32),
        title: &'static str,
        url: &str,
        (id, label, notice): (impl Into<ElementId>, &'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let link = url.to_owned();
        let copy = v_ghost(
            id,
            label,
            move |this, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                this.status_notice = Some(notice.into());
                cx.notify();
            },
            cx,
        );
        qr_detail_row(qr, title, None, url, copy, cx).into_any_element()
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
        let orders_disabled = network_blocked || self.orders_busy;
        let sync_orders = |id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            v_btn(
                id,
                pick(self.orders_busy, "Syncing…", label),
                Btn::Ghost,
                orders_disabled || !connected,
                Self::refresh_techtree_orders,
                cx,
            )
        };
        let mut acct_rows = vec![switch_row(
            "Route Regents lookups & SIWA over Tor",
            "Optional Tor circuit for regents.sh public reads & SIWA RFC 9421 checks. \
             While on, direct-HTTPS Regents Account / Techtree order sync is blocked \
             (zero clearnet bypass).",
            ("regents-tor-switch", self.regents_via_tor, sess.locked),
            cx.listener(|this, enabled: &bool, _, cx| {
                if !this
                    .service
                    .snapshot()
                    .is_ok_and(|snapshot| !snapshot.locked)
                {
                    return;
                }
                this.regents_via_tor = *enabled;
                this.invalidate_in_flight();
                this.siwa_abort.abort_now();
                this.siwa_gen = this.siwa_gen.saturating_add(1);
                this.siwa_busy = false;
                if *enabled {
                    this.cancel_account_and_order_ops_for_tor();
                }
                cx.notify();
            }),
            cx,
        )];
        match &self.account_state {
            PkceDeviceLinkState::Disconnected => acct_rows.push(v_row_btn(
                "Link Regents Account",
                "Not connected · Single-use RFC 7636 PKCE S256 + Ed25519 device link",
                (
                    "regents-start-pkce",
                    pick(
                        self.account_busy,
                        "Starting Link…",
                        "Connect Regents Account…",
                    ),
                    Btn::Primary,
                    network_blocked || self.account_busy,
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
                        middle_truncate(link_id, 18),
                        format_countdown_secs(rem),
                    )
                } else {
                    "PKCE challenge expired — cancel and start a fresh link.".into()
                };
                let reviewed_id = link_id.clone();
                let reviewed_url = qr_url.clone();
                let open = v_btn(
                    "regents-open-pkce-url",
                    "Open in Browser",
                    Btn::Primary,
                    network_blocked || self.account_busy || rem <= 0,
                    move |this, cx| {
                        // The account manager checked the QR origin when it issued this challenge.
                        if let PkceDeviceLinkState::Pending {
                            link_id,
                            qr_url,
                            expires_at_unix,
                            ..
                        } = &this.account_state
                            && link_id == &reviewed_id
                            && qr_url == &reviewed_url
                            && chrono::Utc::now().timestamp() < *expires_at_unix
                            && !this.account_busy
                            && !this.regents_via_tor
                            && super::browser_session_allowed(&this.service)
                        {
                            cx.open_url(qr_url);
                        }
                        cx.notify();
                    },
                    cx,
                );
                let cancel = v_ghost(
                    "regents-cancel-pkce",
                    "Cancel",
                    Self::cancel_pkce_device_link,
                    cx,
                );
                acct_rows.push(row_sub(
                    format!("Approve Regents Link ({short_code})"),
                    sub,
                    btn_pair(open, cancel),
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
            } => {
                acct_rows.push(row_sub(
                    format!("Connected: {account_label}"),
                    format!(
                        "Device {} · {} · {} (read-only)",
                        middle_truncate(device_id, 18),
                        human_plural(*linked_device_count, "device", "devices"),
                        human_plural(*linked_wallet_count, "linked wallet", "linked wallets"),
                    ),
                    btn_pair(
                        sync_orders("regents-refresh-orders-acct", "Refresh Orders", cx),
                        v_btn(
                            "regents-disconnect-acct",
                            pick(self.account_busy, "Disconnecting…", "Disconnect"),
                            Btn::Danger,
                            sess.locked || self.account_busy,
                            Self::disconnect_regents_account,
                            cx,
                        ),
                    ),
                    cx,
                ));
            }
        }

        let mut order_rows = vec![row_sub(
            "Techtree Skill & Environment Uplift Orders",
            "Live authenticated orders from regents.sh with verified SHA-256 .tar.gz downloads.",
            btn_pair(
                quiet_value(
                    human_plural(self.techtree_orders.len(), "order", "orders"),
                    cx,
                ),
                sync_orders("regents-refresh-orders", "Sync Live Orders", cx),
            ),
            cx,
        )];
        for order in &self.techtree_orders {
            let mut sub = format!("{} · {}", order.payment_rail, order.verdict);
            if let (Some(path), Some(sha)) = (&order.verified_saved_path, &order.package_sha256) {
                let saved = middle_truncate(path, 34);
                sub.push_str(&format!(" · Verified {sha:.10}… -> {saved}"));
            }
            let right = if order.package_ready {
                let order_id = order.id.clone();
                v_primary(
                    format!("tt-download-{order_id}"),
                    pick(self.orders_busy, "Downloading…", "Download & Verify"),
                    orders_disabled,
                    move |this, cx| this.verify_and_download_techtree_order(&order_id, cx),
                    cx,
                )
                .into_any_element()
            } else {
                quiet_value(order.verdict.clone(), cx).into_any_element()
            };
            order_rows.push(row_sub(order.title.clone(), sub, right, cx));
        }

        col()
            .id("regents-account-card")
            .child(section_sub(
                "Regents Account & Techtree Deliveries",
                "OAuth PKCE device link across web and Regents Mobile. Local AI, Library, \
                 Anonymous Cloud, and local wallets need no account.",
                cx,
            ))
            .when(!allowed, |el| {
                let anchor = cloud_settings_anchor(sess.offline_session_enforced);
                let open = cx.listener(move |this, _, window, cx| {
                    if let Some(ws) = this.workspace.upgrade() {
                        ws.update(cx, |w, cx| w.open_settings_at(anchor, window, cx));
                    }
                });
                let settings = act_btn("regents-account-connections", "Open Settings", Btn::Ghost, open);
                el.child(banner(
                    NoticeTone::SecurityOrange,
                    "Account sync paused",
                    "Account linking and Techtree downloads require All modes with Offline Session off.",
                    cx,
                ).child(row_wrap().child(settings)))
            })
            .child(grouped_rows("regents-acct-group", acct_rows, cx))
            .child(grouped_rows("regents-techtree-orders", order_rows, cx))
    }

    fn build_companion_status_rows(
        &self,
        sess: &AppSession,
        online: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let comp = &self.companion;
        let has_bin = comp.available;
        let local_only = !online || !has_bin;
        let persisted = if local_only {
            comp.bridge.has_local_pairing_files()
        } else {
            !comp.bridge.has_peer() && comp.bridge.has_persisted_pairing()
        };
        let unpair_disabled = sess.locked || comp.busy.is_some();
        let can_pair = !local_only && !unpair_disabled;
        let invite = comp
            .invite
            .as_ref()
            .map(|inv| (inv, inv.expires_at_unix - now));
        let invite_button = |id, label, kind, cx: &mut Context<Self>| {
            let start = Self::start_companion_pairing_invite;
            v_btn(id, label, kind, !can_pair, start, cx)
        };
        let invite_generation = comp.invite_generation;
        let labeled = |row: Div, id: &'static str, role, label: String| {
            row.id(id).role(role).aria_label(label).test_support()
        };

        let title = match (comp.busy, &comp.pending_device, &comp.paired_device) {
            (Some(busy), ..) => busy.to_owned(),
            _ if local_only && persisted => "Phone Companion data saved on this computer".into(),
            _ if !has_bin => "Phone Companion unavailable".into(),
            _ if comp.error.is_some() => "Phone status unknown. Refresh to check again.".into(),
            (_, Some(pending), _) => format!("Pairing request waiting: {pending}"),
            _ if !comp.devices.is_empty() => {
                let count = human_plural(comp.devices.len(), "device", "devices");
                format!("Paired ({count})")
            }
            (_, _, Some(device)) => format!("Paired: {device}"),
            _ if invite.is_some_and(|(_, rem)| rem > 0) => {
                "Waiting for your phone to scan the QR code".into()
            }
            _ if persisted => "Phone pairing saved. Refresh to check details.".into(),
            _ => pick(online, "Ready to pair", "Phone Companion paused").into(),
        };
        let sub = if !has_bin {
            "Install a signed copy of Cloak that includes Phone Companion.".to_owned()
        } else if !online {
            "Your privacy settings have paused phone connections.".to_owned()
        } else {
            format!(
                "Fingerprint {} · LAN {} · Failover {} · \
                 Bonjour {CLOAK_HANDOFF_BONJOUR_SERVICE} (port {CLOAK_HANDOFF_DEFAULT_PORT})",
                comp.fingerprint.as_deref().unwrap_or("pending"),
                comp.lan_origin.as_deref().unwrap_or("detecting on check"),
                comp.tailscale_origin.as_deref().unwrap_or("none"),
            )
        };
        let refresh = v_btn(
            "phone-refresh-status",
            "Refresh",
            Btn::Ghost,
            !can_pair,
            Self::refresh_companion_status,
            cx,
        );
        let label = pick(invite.is_some(), "Regenerate QR", "Prepare 5m QR");
        let create = invite_button("phone-create-qr", label, Btn::Primary, cx);
        let actions = btn_pair(refresh, create).gap_1();
        let row = adaptive_row(title.clone(), Some(sub.clone().into()), actions, cx);
        let status = labeled(row, "phone-status", Role::Status, title);
        let mut rows = vec![status.aria_description(sub).into_any_element()];

        if let Some(err) = &comp.error {
            let error = banner(
                NoticeTone::ErrorRed,
                "Phone Companion Error",
                err.clone(),
                cx,
            );
            let status = labeled(error, "phone-error", Role::Status, err.clone());
            rows.push(status.into_any_element());
        }

        if let Some((inv, rem)) = invite {
            let expired = rem <= 0;
            let (id, kind) = if expired {
                ("phone-regen-expired-qr", Btn::Primary)
            } else {
                ("phone-regen-qr", Btn::Ghost)
            };
            let regenerate = invite_button(id, "Regenerate", kind, cx);
            let cancel = v_ghost(
                "phone-clear-qr",
                "Cancel",
                move |this, cx| this.cancel_companion_invite(invite_generation, cx),
                cx,
            );
            if expired {
                rows.push(row_sub(
                    "Pairing QR Expired",
                    "This 5-minute pairing invitation expired. Generate a fresh QR to pair your phone.",
                    btn_pair(regenerate, cancel),
                    cx,
                ));
            } else {
                let pin = inv
                    .spki_pin
                    .as_deref()
                    .map(|pin| format!(" · TLS pin {pin:.12}…"))
                    .unwrap_or_default();
                let addr = inv
                    .lan_origin
                    .as_deref()
                    .or(inv.tailscale_origin.as_deref())
                    .unwrap_or("LAN");
                let copy = v_ghost(
                    "phone-copy-qr-link",
                    "Copy Pairing Link",
                    Self::copy_companion_invite_url,
                    cx,
                );
                let heading = format!("Pairing QR · Expires in {}", format_countdown_secs(rem));
                let panel = qr_detail_row(
                    ("phone-companion-qr-canvas", inv.qr_matrix.clone(), 196.0),
                    heading.clone(),
                    Some(format!("{addr}{pin} · Single-use invitation").into()),
                    &inv.url,
                    btn_pair(copy, regenerate).gap_1().child(cancel),
                    cx,
                );
                let group = labeled(panel, "phone-companion-qr-panel", Role::Group, heading);
                rows.push(group.py_2p5().into_any_element());
            }
        }

        if let Some(pending) = &comp.pending_device {
            let request = comp.pending_request_id.as_deref();
            let req = middle_truncate(request.unwrap_or("pending"), 18);
            let disabled = !can_pair || request.is_none();
            let mut decision = |id, label, kind, allow| {
                let resolve = move |this: &mut Self, cx: &mut Context<Self>| {
                    this.resolve_pending_companion_device(allow, invite_generation, cx)
                };
                v_btn(id, label, kind, disabled, resolve, cx)
            };
            let allow = decision("phone-approve-pending", "Allow", Btn::Primary, true);
            let deny = decision("phone-deny-pending", "Deny", Btn::Ghost, false);
            rows.push(row_sub(
                format!("Pending Phone Request: {pending}"),
                format!(
                    "Request ID {req} · Verify device name matches your phone before allowing."
                ),
                btn_pair(allow, deny),
                cx,
            ));
        }

        for (items, approval) in [(&comp.approvals, true), (&comp.inbox, false)] {
            let (prefix, label, detail) = if approval {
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
                let action = v_btn(
                    format!("{prefix}-{id}"),
                    label,
                    Btn::Ghost,
                    !can_pair,
                    move |this, cx| this.dismiss_companion_item(&id, approval, cx),
                    cx,
                )
                .accessibility_label(format!("{label} · {}", item.title));
                rows.push(row_sub(item.title.clone(), detail, action, cx));
            }
        }

        for dev in &comp.devices {
            let device_id = dev.id.clone();
            let caps_txt = if dev.capabilities.is_empty() {
                "standard".to_owned()
            } else {
                end_truncate(&dev.capabilities.join(", "), 44)
            };
            let unpair_id = format!("phone-unpair-{device_id:.8}");
            let kind = pick(dev.device_kind.is_empty(), "phone", &dev.device_kind);
            rows.push(v_row_btn(
                format!("{} ({kind})", dev.name),
                format!(
                    "ID {} · {caps_txt} · key={}",
                    middle_truncate(&dev.id, 16),
                    pick(dev.has_public_key, "pinned", "token")
                ),
                (unpair_id, "Unpair", Btn::Ghost, !can_pair),
                move |this, cx| this.unpair_companion_device(Some(device_id.clone()), cx),
                cx,
            ));
        }
        let show_unpair_all = if comp.devices.is_empty() {
            comp.paired_device.is_some() || persisted
        } else {
            local_only
        };
        if show_unpair_all {
            let scope = pick(
                local_only,
                "Remove all phone pairings and connection settings from this computer. Reconnect to unpair one phone.",
                "Disconnect all paired phones.",
            );
            let unpair = v_btn(
                "phone-unpair-all",
                "Unpair",
                Btn::Ghost,
                unpair_disabled,
                |this, cx| this.unpair_companion_device(None, cx),
                cx,
            );
            rows.push(row_sub("Unpair All", scope, unpair.tooltip(scope), cx));
        }

        let backup_status = match comp.guardian {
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
        let actions = if comp.guardian == GuardianStatus::ConfirmClear {
            let cancel_clear = |this: &mut Self, cx: &mut Context<Self>| {
                this.companion.cancel_guardian_clear();
                cx.notify();
            };
            let cancel = v_ghost("phone-guardian-clear-cancel", "Cancel", cancel_clear, cx);
            let confirm = v_btn(
                "phone-guardian-clear-confirm",
                "Clear Staged Backup",
                Btn::Danger,
                !can_pair,
                Self::clear_guardian_copy,
                cx,
            );
            btn_pair(confirm, cancel)
        } else {
            let stage = btn(
                "phone-guardian-open",
                "Stage Backup…",
                Btn::Ghost,
                true,
                |_, _, _| {},
            )
            .tooltip(backup_status);
            row_wrap()
                .child(stage)
                .when(comp.guardian == GuardianStatus::Staged, |row| {
                    row.child(v_btn(
                        "phone-guardian-clear",
                        "Clear Staged Backup…",
                        Btn::Ghost,
                        !can_pair,
                        |this, cx| {
                            if this.companion.guardian == GuardianStatus::Staged {
                                this.companion.guardian = GuardianStatus::ConfirmClear;
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                })
        };
        let title = "Guardian Vault";
        let row = adaptive_row(title, Some(backup_status.into()), actions, cx);
        let status = labeled(row, "phone-guardian-status", Role::Status, title.into());
        rows.push(status.aria_description(backup_status).into_any_element());
        rows
    }

    fn build_mobile_rows(
        &self,
        sess: &AppSession,
        online: bool,
        live: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = if live {
            self.build_companion_status_rows(sess, online, now, cx)
        } else {
            Vec::new()
        };
        rows.push(kv_sub(
            "Cloak Mesh Peers (Pinned TLS SPKI + Ed25519)",
            "Remote GPU hosts pinned via 64-hex SPKI SHA-256 and Ed25519 public key.",
            human_plural(self.mesh_peers.len(), "mesh peer", "mesh peers"),
            cx,
        ));
        for peer in &self.mesh_peers {
            let peer_id = peer.id.clone();
            let remove_id = format!("mesh-unpair-{peer_id}");
            let state = pick(!online, "Paused", pick(peer.enabled, "Ready", "Disabled"));
            rows.push(v_row_btn(
                format!("{} ({})", peer.name, peer.id),
                format!(
                    "{} · spki:{}… · ed25519:{}… · {state}",
                    peer.base_url,
                    &peer.spki_sha256_pin[..12.min(peer.spki_sha256_pin.len())],
                    &peer.ed25519_pubkey_hex[..12.min(peer.ed25519_pubkey_hex.len())]
                ),
                (remove_id, "Remove", Btn::Ghost, sess.locked),
                move |this, cx| this.unpair_mesh_peer(&peer_id, cx),
                cx,
            ));
        }
        rows
    }

    fn build_aztec_queue_rows(
        &self,
        sess: &AppSession,
        is_macos: bool,
        live: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !AZTEC_PREVIEW_STUB_ENABLED {
            return vec![row_sub(
                "aztec-zktls Revolut Handoff",
                "Disabled in production builds until live zkTLS verifier and Aztec PXE runtime pack ship.",
                quiet_value("Disabled", cx),
                cx,
            )];
        }
        let sum = self.aztec_companion_summary(sess);
        let can_net = live
            && !sess.locked
            && !sess.offline_session_enforced
            && sess.security_profile != SecurityProfile::LocalOnly
            && sess.tor_available;
        let paired = live && self.paired_aztec_fingerprint().is_some();
        let count = human_plural(
            sum.pending_handoff_count,
            "active handoff",
            "active handoffs",
        );
        let new_intent = v_btn(
            "aztec-create-handoff",
            "New Intent",
            Btn::Ghost,
            !can_net || !is_macos || !paired,
            Self::create_aztec_zktls_handoff,
            cx,
        );
        let mut rows = vec![row_sub(
            "aztec-zktls Revolut Handoff (Unverified Preview Stub)",
            format!(
                "{}{} · Status: {} · Tor: {} · PXE ready: {} · Revolut rail: {} · {}",
                sum.network,
                pick(sum.is_preview_network, " · Preview", ""),
                sum.status,
                sum.tor_posture,
                sum.pxe_ready,
                sum.revolut_rail_enabled,
                sum.shielded_balance_text.as_deref().unwrap_or(pick(
                    paired,
                    "No active shielded balance",
                    "Pair Regents Mobile first"
                ))
            ),
            btn_pair(quiet_value(count, cx), new_intent).gap_1(),
            cx,
        )];

        for handoff in &self.aztec_handoffs {
            let status = handoff.effective_status(now);
            let session_id = &handoff.session_id;
            let valid_url = handoff
                .qr_url
                .as_deref()
                .filter(|url| AztecHandoffQRCodec::parse_url(url).is_some());
            let cached_qr = self
                .expanded_aztec_qr
                .as_ref()
                .filter(|(id, _)| id == session_id)
                .map(|(_, matrix)| matrix);
            let staged = self.staged_aztec_ids.contains(session_id);
            let has_proof = handoff.proof_commitment.is_some();
            let can_proof =
                status == AztecZkTlsStatus::IntentReady && !has_proof && can_net && is_macos;
            let can_approve = status == AztecZkTlsStatus::AwaitingDesktopApproval
                && has_proof
                && !staged
                && can_net
                && is_macos;
            let proof_note = handoff
                .proof_commitment
                .as_deref()
                .map(|proof| format!("unverified commitment {}", middle_truncate(proof, 18)))
                .unwrap_or_else(|| "awaiting mobile zkTLS proof".into());
            let actions = if !status.is_terminal() {
                let label = pick(staged, "Approved", "Approve Stub");
                let decisions = [
                    ("aztec-approve", label, Btn::Primary, !can_approve, true),
                    ("aztec-decline", "Decline", Btn::Ghost, sess.locked, false),
                ];
                row_wrap()
                    .gap_1()
                    .when_some(valid_url, |row, url| {
                        let id = session_id.clone();
                        let url = url.to_owned();
                        row.child(v_ghost(
                            format!("aztec-qr-toggle-{session_id}"),
                            pick(cached_qr.is_some(), "Hide QR", "Show QR"),
                            move |this, cx| this.toggle_aztec_qr(id.clone(), &url, cx),
                            cx,
                        ))
                    })
                    .when(!has_proof, |row| {
                        let id = session_id.clone();
                        row.child(v_btn(
                            format!("aztec-proof-{session_id}"),
                            "Stage Stub Proof",
                            Btn::Ghost,
                            !can_proof,
                            move |this, cx| this.submit_aztec_zktls_proof(&id, cx),
                            cx,
                        ))
                    })
                    .children(decisions.map(|(prefix, label, kind, disabled, approve)| {
                        let id = session_id.clone();
                        v_btn(
                            format!("{prefix}-{id}"),
                            label,
                            kind,
                            disabled,
                            move |this, cx| this.reconcile_aztec_handoff(&id, approve, cx),
                            cx,
                        )
                    }))
                    .into_any_element()
            } else {
                quiet_value(status.display_label(), cx).into_any_element()
            };
            rows.push(row_sub(
                format!(
                    "{} ({})",
                    handoff.expected_amount_display,
                    handoff.revolut_revtag.as_deref().unwrap_or("Revolut")
                ),
                format!(
                    "{} · {} · rev {} · {proof_note} · {}",
                    handoff.zk_tls_scheme.display_label(),
                    status.display_label(),
                    handoff.revision,
                    handoff
                        .aztec_recipient_short
                        .as_deref()
                        .unwrap_or("no recipient")
                ),
                actions,
                cx,
            ));
            if let Some(qr_matrix) = cached_qr
                && !status.is_terminal()
                && let Some(qr_url) = valid_url
            {
                rows.push(Self::copy_qr_row(
                    (
                        format!("aztec-qr-canvas-{session_id}"),
                        Some(Arc::clone(qr_matrix)),
                        156.0,
                    ),
                    "aztec-zktls Mobile Handoff QR",
                    qr_url,
                    (
                        format!("aztec-copy-qr-{session_id}"),
                        "Copy Handoff Link",
                        "Copied aztec-zktls handoff link.",
                    ),
                    cx,
                ));
            }
        }
        rows
    }

    pub(super) fn render_mobile_content(
        &self,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let caps = self.service.platform_capabilities();
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let now = chrono::Utc::now().timestamp();
        let live = self.break_ui_mode(cx) == BreakUiMode::Normal;
        let comp_rows = self.build_mobile_rows(sess, online, live, now, cx);
        let aztec_rows = self.build_aztec_queue_rows(sess, caps.os == "macos", live, now, cx);
        col()
            .id(pick(
                live,
                "regents-phone-companion-card",
                "regents-mobile-preview",
            ))
            .when(live, |el| {
                let home = act_btn(
                    "phone-agent-home",
                    "Open Agent Home",
                    Btn::Ghost,
                    cx.listener(|this, _, window, cx| {
                        if let Some(ws) = this.workspace.upgrade() {
                            let dest = CloakDestination::Apps {
                                sub: AppsSubRoute::AgentHome,
                            };
                            ws.update(cx, |w, cx| w.navigate_destination(dest, window, cx));
                        }
                    }),
                );
                el.child(adaptive_row(
                    "Phone Companion",
                    Some(
                        "Refresh checks saved pairings. It can’t tell whether a phone is online. \
                         View or stop Nanocode tasks in Agent Home on this computer."
                            .into(),
                    ),
                    home,
                    cx,
                ))
            })
            .when(AZTEC_PREVIEW_STUB_ENABLED && caps.os != "macos", |el| {
                el.child(banner(
                    NoticeTone::Neutral,
                    "The Revolut zkTLS handoff preview requires macOS.",
                    format!("This computer runs {} on {}.", caps.os, caps.arch),
                    cx,
                ))
            })
            .child(grouped_rows(
                pick(live, "phone-companion-status-group", "regents-mesh-preview"),
                comp_rows,
                cx,
            ))
            .child(grouped_rows("aztec-zktls-queue-group", aztec_rows, cx))
    }

    pub(crate) fn render_agents_modal(
        &self,
        sess: &AppSession,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let online = regents_online_allowed(sess.security_profile, sess.offline_session_enforced);
        let has_code = self
            .siwa_code_input
            .as_ref()
            .is_some_and(|input| !input.read(cx).value().trim().is_empty());
        let selected = self
            .selected_siwa_id
            .as_deref()
            .and_then(|id| self.siwa_agents.iter().find(|agent| agent.agent_id == id));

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
        modal_frame(
            "regents-agents-modal",
            "Regents Agents (SIWA)",
            Some("Create local identities offline or pair with your Regents account.".into()),
            "agents-modal-done",
            cx.listener(|this, _, window, cx| {
                this.close_agents_modal(window, cx);
                cx.notify();
            }),
            cx,
        )
        .border_color(rgb(NoticeTone::InfoBlue.border_hex(cx.theme().is_dark())))
        .child(if self.siwa_agents.is_empty() {
            quiet_value("No local SIWA identities found in this profile yet.", cx)
                .into_any_element()
        } else {
            row_wrap()
                .w_full()
                .children(self.siwa_agents.iter().map(|agent| {
                    let agent_id = agent.agent_id.clone();
                    let mut label = end_truncate(&agent.name, 32);
                    if agent.paired {
                        label.push_str(" · Paired");
                    }
                    v_choice(
                        format!("siwa-select-{agent_id}"),
                        label,
                        self.selected_siwa_id.as_ref() == Some(&agent_id),
                        move |this, cx| {
                            this.selected_siwa_id = Some(agent_id.clone());
                            cx.notify();
                        },
                        cx,
                    )
                }))
                .into_any_element()
        })
        .when_some(selected, |el, agent| {
            el.child(
                muted_card_box("siwa-selected-agent-panel", cx)
                    .p_2p5()
                    .gap_1()
                    .child(section_heading_xs(format!(
                        "{} · {} · {}",
                        agent.name,
                        agent.status,
                        pick(agent.paired, "Pairing recorded", "On this device")
                    )))
                    .child(quiet_value(
                        format!(
                            "{} · {}",
                            middle_truncate(&agent.address, 18),
                            agent.active_grants_summary
                        ),
                        cx,
                    ))
                    .child(v_btn(
                        "siwa-check-status-btn",
                        pick(self.siwa_busy, "Checking…", "Check Remote SIWA Status"),
                        Btn::Ghost,
                        !online || sess.locked || self.siwa_busy,
                        Self::check_selected_siwa_status,
                        cx,
                    )),
            )
        })
        .child(input_bar(
            "siwa-agent-name-input",
            self.siwa_name_input.as_ref(),
            btn(
                "siwa-create-agent-btn",
                pick(self.siwa_busy, "Working…", "Create Local Agent"),
                Btn::Ghost,
                sess.locked || self.siwa_busy,
                cx.listener(|this, _, window, cx| this.create_local_siwa_agent(window, cx)),
            ),
        ))
        .child(input_bar(
            "siwa-pair-code-input",
            self.siwa_code_input.as_ref(),
            btn(
                "siwa-pair-agent-btn",
                pick(self.siwa_busy, "Pairing…", "Pair Agent"),
                Btn::Primary,
                !online || sess.locked || !has_code || selected.is_none() || self.siwa_busy,
                cx.listener(|this, _, window, cx| this.pair_selected_siwa_agent(window, cx)),
            ),
        ))
        .child(row_wrap().children(links.map(|(id, label, sphere)| {
            act_btn(
                id,
                label,
                Btn::Ghost,
                cx.listener(move |this, _, window, cx| {
                    this.close_agents_modal(window, cx);
                    this.open_sphere(sphere, window, cx);
                }),
            )
        })))
    }
}
