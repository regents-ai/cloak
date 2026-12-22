//! Installation feedback and binary verification controls.

use cloak_core::gnosis_vpn::{
    BinaryPinState, GnosisVpnBinaryRole as Role, GnosisVpnBinaryStatus, GnosisVpnWorkspaceSnapshot,
    normalize_sha256_hex,
};
use cloak_desktop_service::domains::gnosis_vpn::Job::ChangePin;
use cloak_ui_kit::{Btn, NoticeTone, Row, StatusPill, UiSurface};
use gpui_kit::*;

use super::super::shell::choice_bar;
use super::{State, WorkspaceWindow, clean, reachability_label};

fn pin_state_label(state: BinaryPinState) -> (&'static str, NoticeTone) {
    match state {
        BinaryPinState::Verified => ("Verified", NoticeTone::LiveGreen),
        BinaryPinState::Unpinned => ("Unpinned", NoticeTone::SecurityOrange),
        BinaryPinState::HashMismatch => ("SHA-256 mismatch", NoticeTone::ErrorRed),
        BinaryPinState::NotInstalled => ("Not installed", NoticeTone::Neutral),
        BinaryPinState::UnsafePath => ("Unsafe path", NoticeTone::ErrorRed),
        BinaryPinState::Unreadable => ("Restricted permissions", NoticeTone::Neutral),
    }
}

pub(super) fn manual_refresh_feedback(snap: &GnosisVpnWorkspaceSnapshot, checked: &str) -> String {
    let ctl = snap
        .verification
        .binaries
        .iter()
        .find(|b| b.role == Role::Ctl);
    match ctl.map(|b| b.state) {
        Some(BinaryPinState::NotInstalled) | None => {
            if snap.verification.install_guide.native_daemon_supported {
                format!(
                    "Checked at {checked} — gnosis_vpn-ctl is still not installed in standard \
                     paths. Complete Steps 1–2 above, then click Check Installation again."
                )
            } else {
                format!(
                    "Checked at {checked} — native Gnosis VPN daemon is not published for this OS \
                     yet."
                )
            }
        }
        Some(BinaryPinState::Unpinned) => {
            let path = ctl
                .and_then(|b| b.resolved_path.as_deref())
                .unwrap_or("standard install path");
            format!(
                "Checked at {checked} — found gnosis_vpn-ctl at {path}. Click Use Detected \
                 SHA-256 and Confirm & Pin to enable."
            )
        }
        Some(BinaryPinState::HashMismatch) => format!(
            "Checked at {checked} — installed gnosis_vpn-ctl SHA-256 differs from your saved pin. \
             Re-verify against the official release checksum before updating."
        ),
        Some(BinaryPinState::UnsafePath) => format!(
            "Checked at {checked} — found gnosis_vpn-ctl in an unsafe or symlinked location. \
             Reinstall using the official package."
        ),
        Some(BinaryPinState::Unreadable) => format!(
            "Checked at {checked} — gnosis_vpn-ctl could not be read due to file permissions."
        ),
        Some(BinaryPinState::Verified) => {
            let (lbl, _) = reachability_label(snap.daemon.reachability);
            let detail = snap
                .daemon
                .message
                .as_deref()
                .filter(|m| !m.trim().is_empty())
                .map(|m| format!(" · {}", clean(m)))
                .unwrap_or_default();
            format!("Checked at {checked} — gnosis_vpn-ctl verified ({lbl}{detail}).")
        }
    }
}

impl WorkspaceWindow {
    pub(super) fn render_vpn_pin_controls(
        &self,
        st: &State,
        role: Role,
        binary: Option<&GnosisVpnBinaryStatus>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let v = &st.gnosis_vpn;
        let roles = Role::ALL.map(|r| (r, r.key()));
        let choose = choice_bar(
            "vpn-role",
            role,
            &roles,
            &self.window_id,
            |s, r| s.gnosis_vpn.pin_role = Some(r),
            cx,
        );
        let (st_lbl, st_tone) = binary.map_or(("Not checked", NoticeTone::Neutral), |b| {
            pin_state_label(b.state)
        });
        let detail = binary.map_or_else(
            || "Click Check Installation to inspect local Gnosis VPN binaries.".into(),
            |b| {
                let path = b
                    .resolved_path
                    .as_deref()
                    .map(|p| format!("{p} · "))
                    .unwrap_or_default();
                let msg = b.detail.as_deref().map(clean).unwrap_or_default();
                format!("{path}{msg}")
            },
        );
        let mut out = vec![Row::sub(
            format!("Target Binary · {}", role.binary_name()),
            detail,
            UiSurface::row_wrap()
                .child(StatusPill::label(st_lbl, st_tone, cx))
                .child(choose),
            cx,
        )];
        if let Some(obs) = binary.and_then(|b| b.observed_sha256.clone()) {
            let obs_fill = obs.clone();
            let fill_btn = Btn::of(
                "vpn-use-observed-sha",
                "Use Detected SHA-256",
                Btn::Ghost,
                busy,
                cx.listener(move |w, _, _, cx| {
                    let hash = obs_fill.clone();
                    w.pf_update(cx, |s| {
                        s.gnosis_vpn.pin_hash_draft = hash;
                        s.gnosis_vpn.pending_sync_pin = true;
                        s.gnosis_vpn.last_error = None;
                        s.gnosis_vpn.last_notice = Some(
                            "Filled detected SHA-256. Compare it with your terminal checksum, then \
                             click Confirm & Pin SHA-256."
                                .into(),
                        );
                    });
                }),
            );
            out.push(Row::selectable(
                "vpn-observed-sha",
                format!("Detected {} SHA-256", role.binary_name()),
                obs,
                true,
                fill_btn,
                cx,
            ));
        }
        let valid_hex = normalize_sha256_hex(&v.pin_hash_draft).is_some();
        let has_file = binary.is_some_and(|b| b.resolved_path.is_some());
        let is_pinned = binary.is_some_and(|b| b.pinned_sha256.is_some());
        let pin_btn = self.vpn_btn(
            "vpn-pin-confirm",
            "Confirm & Pin SHA-256",
            Btn::Primary,
            busy || !valid_hex || !has_file,
            ChangePin(role, Some(v.pin_hash_draft.clone())),
            cx,
        );
        let unpin_btn = self.vpn_btn(
            "vpn-unpin",
            "Unpin",
            Btn::Ghost,
            busy || !is_pinned,
            ChangePin(role, None),
            cx,
        );
        let bar = UiSurface::input_bar(
            "vpn-pin-hash-bar",
            v.pin_input.as_ref(),
            Btn::pair(pin_btn, unpin_btn),
        );
        out.push(bar.into_any_element());
        out
    }
}
