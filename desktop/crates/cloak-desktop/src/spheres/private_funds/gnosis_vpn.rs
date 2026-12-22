//! Native GPUI `Private → Gnosis VPN` (HOPR mixnet) workspace.
//!
//! Guides first-time users top-to-bottom (`Step 1` → `Step 2` → … → `Check Installation` →
//! `Confirm & Pin SHA-256` → `Start Worker`), provides explicit manual Refresh feedback with
//! timestamps, and enforces `ApprovalBindingV3` + OS owner presence on tunnel transitions.

use chrono::Utc;
use cloak_core::gnosis_vpn::{
    BinaryPinState, GNOSIS_VPN_GENESIS_URL, GNOSIS_VPN_LATEST_VERSION, GNOSIS_VPN_RELEASES_URL,
    GnosisVpnActionKind::*, GnosisVpnActionRequest, GnosisVpnApprovalReview,
    GnosisVpnBinaryRole as Role, GnosisVpnBinaryStatus, GnosisVpnConnectionPhase,
    GnosisVpnDestination, GnosisVpnReachability, GnosisVpnWorkspaceSnapshot, build_install_guide,
    current_platform_label, normalize_sha256_hex, tor_vs_mixnet_comparison,
};
use cloak_desktop_service::domains::gnosis_vpn::{Job, Job::*, Review};
use cloak_desktop_service::domains::wallet_review::private_funds_policy::PrivateFundsRailId;
use cloak_ui_kit::{
    BreakUiMode, Btn, FormPageBuilder, Format, NoticeTone, Row, StatusPill, UiSurface, WindowStore,
};
use gpui_kit::component::input::InputState;
use gpui_kit::*;

use crate::spheres::shared_integration::open_external_url_confirm_dialog;
use crate::workspace::WorkspaceWindow;

use super::models::{PrivateListRow, mask_if_shielded, sanitize_untrusted as clean};
use super::rail_panels::RailPanel;
use super::shell::{choice_bar, defer_pf};
use super::state::{
    InputBinder, PrivateFundsUiState as State, ensure_rail_inputs, sync_input_pairs,
    with_window_state,
};

#[derive(Clone, Default)]
pub(super) struct GnosisVpnPanelState {
    pub snapshot: Option<(GnosisVpnWorkspaceSnapshot, bool)>,
    pub snapshot_loaded: bool,
    pub selected_dest: String,
    pub pin_role: Option<Role>,
    pub pin_hash_draft: String,
    pub pin_input: Option<Entity<InputState>>,
    pub pending_sync_pin: bool,
    pub pending_review: Option<Review>,
    pub pending_proposal_id: Option<String>,
    pub status_seq: Option<u64>,
    pub action_seq: Option<u64>,
    pub last_checked: Option<String>,
    pub last_notice: Option<String>,
    pub last_error: Option<String>,
    pub show_binaries: bool,
    pub show_explainer: bool,
}

impl GnosisVpnPanelState {
    fn role(&self) -> Role {
        self.pin_role.unwrap_or(Role::Ctl)
    }

    fn review(&mut self, review: Option<Review>, id: Option<String>) {
        (self.pending_review, self.pending_proposal_id) = (review, id);
        self.last_error = None;
    }

    pub(super) fn cancel_in_flight(&mut self) {
        (self.action_seq, self.status_seq) = (None, None);
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.review(None, None);
        self.cancel_in_flight();
        if hard {
            let input = self.pin_input.take();
            *self = Self::default();
            self.pin_input = input;
            self.pending_sync_pin = true;
        } else {
            self.snapshot_loaded = false;
        }
    }

    fn create_input(&mut self, mut b: InputBinder<'_, '_>) -> Vec<Subscription> {
        let ent = b.text(
            "64-hex SHA-256 digest for selected binary…",
            &self.pin_hash_draft,
            80,
            |s, v| s.gnosis_vpn.pin_hash_draft = v,
        );
        self.pin_input = Some(ent);
        b.finish()
    }
}

fn sorted_destinations(dests: &[GnosisVpnDestination]) -> Vec<&GnosisVpnDestination> {
    let mut rows: Vec<_> = dests.iter().collect();
    rows.sort_by_cached_key(|d| {
        let rank = (!d.is_active, !d.ready_to_connect, !d.is_recent);
        let score = std::cmp::Reverse(d.percent_of_best.unwrap_or(0));
        (rank, score, d.display_name.to_lowercase())
    });
    rows
}

pub(super) fn gnosis_vpn_exit_rows(st: &State, hidden: bool) -> Vec<PrivateListRow> {
    let dests = st
        .gnosis_vpn
        .snapshot
        .as_ref()
        .map_or(&[][..], |(s, _)| s.daemon.destinations.as_slice());
    sorted_destinations(dests)
        .into_iter()
        .map(|d| {
            let info = [d.country.as_deref(), d.last_error.as_deref()];
            let ready = Format::pick(d.ready_to_connect, "Ready", "Busy");
            let status = Format::pick(
                d.is_active,
                "Active",
                Format::pick(d.is_recent, "Recent", ready),
            );
            let tone = if d.is_active {
                NoticeTone::LiveGreen
            } else if d.is_recent || d.ready_to_connect {
                NoticeTone::InfoBlue
            } else {
                NoticeTone::Neutral
            };
            PrivateListRow {
                id: d.id.clone(),
                primary: clean(&d.display_name),
                secondary: clean(&info.into_iter().flatten().collect::<Vec<_>>().join(" · ")),
                trailing_value: mask_if_shielded(&format!("{} hops", d.hops), hidden),
                status_label: status.into(),
                status_tone: tone,
                action_label: Some("Select Exit"),
                action_payload: Some(d.id.clone()),
            }
        })
        .collect()
}

fn reachability_label(r: GnosisVpnReachability) -> (&'static str, NoticeTone) {
    use GnosisVpnReachability::*;
    match r {
        Ready => ("Ready", NoticeTone::LiveGreen),
        WorkerOffline => ("Worker offline", NoticeTone::SecurityOrange),
        WorkerRestarting => ("Restarting", NoticeTone::InfoBlue),
        InUseByOtherUser => ("In use by another user", NoticeTone::SecurityOrange),
        RootCannotOwnWorker => ("Root cannot own worker", NoticeTone::SecurityOrange),
        NotInstalled => ("Not installed", NoticeTone::Neutral),
        UnverifiedBinary => ("Pin required", NoticeTone::SecurityOrange),
        DaemonStopped => ("Daemon offline", NoticeTone::SecurityOrange),
        ProtocolMismatch => ("Protocol mismatch", NoticeTone::ErrorRed),
        Error => ("Error", NoticeTone::ErrorRed),
    }
}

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

fn manual_refresh_feedback(snap: &GnosisVpnWorkspaceSnapshot, checked: &str) -> String {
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

fn ensure_gnosis_pin_input(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    ensure_rail_inputs(w, cx, wid, |st, b| {
        st.gnosis_vpn
            .pin_input
            .is_none()
            .then(|| st.gnosis_vpn.create_input(b))
    });
}

fn sync_gnosis_pin_input(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    let pair = with_window_state(cx, wid, |s| {
        s.gnosis_vpn.pending_sync_pin = false;
        let ent = s.gnosis_vpn.pin_input.clone()?;
        Some((ent, s.gnosis_vpn.pin_hash_draft.clone()))
    });
    sync_input_pairs(w, cx, pair);
}

impl WorkspaceWindow {
    pub(super) fn handle_gnosis_vpn_row_action(&self, op: &str, id: &str, cx: &mut Context<Self>) {
        if op == "Select Exit" {
            self.pf_update(cx, |s| {
                s.gnosis_vpn.review(None, None);
                s.invalidate_clear_sign("HOPR exit destination changed — re-stage review.");
                s.gnosis_vpn.selected_dest = id.into();
                s.gnosis_vpn.last_notice = Some(format!(
                    "Selected HOPR exit {}. Review and Confirm to connect.",
                    clean(id)
                ));
            });
        }
    }

    pub(super) fn vpn_job(&self, job: Job, user_initiated: bool, cx: &mut Context<Self>) {
        let is_refresh = matches!(job, Refresh);
        let is_pin = matches!(job, ChangePin(..));
        let slot: fn(&mut GnosisVpnPanelState) -> &mut Option<u64> = if is_refresh {
            |v| &mut v.status_seq
        } else {
            |v| &mut v.action_seq
        };
        let stop = matches!(&job, Execute(r) if r.action.is_teardown());
        let online = matches!(job, Prepare(..))
            || matches!(&job, Execute(r) if r.action.requires_approval_binding());
        let (seq, (ui, sgen, epoch)) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            let v = &mut s.gnosis_vpn;
            *slot(v) = Some(seq);
            v.last_error = None;
            if user_initiated && is_refresh {
                v.last_notice = Some("Checking Gnosis VPN installation and daemon status…".into());
            }
            if matches!(job, Prepare(..) | Execute(_)) {
                v.review(None, None);
            }
            (seq, s.wallet_read_scope())
        });
        cx.notify();
        let svc = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let result = smol::unblock(move || svc.gnosis_vpn_job(job, sgen, epoch)).await;
            let _ = weak.update(cx, |this, cx| {
                let stale = if online {
                    this.pf_posture_stale(sgen, epoch)
                } else {
                    !this.service.snapshot().is_ok_and(|n| {
                        !n.locked && n.service_generation == sgen && n.policy_epoch == epoch
                    })
                };
                let checked = Utc::now().format("%H:%M:%S UTC").to_string();
                this.pf_update(cx, |s| {
                    let v = &mut s.gnosis_vpn;
                    if s.ui_generation != ui || *slot(v) != Some(seq) {
                        return;
                    }
                    *slot(v) = None;
                    match result {
                        Err(e) if stop => s.set_error(clean(&e.to_string())),
                        _ if stale => {}
                        Err(e) => {
                            v.last_notice = None;
                            v.last_error = Some(clean(&e.to_string()));
                        }
                        Ok((Some((snap, managed)), _)) => {
                            v.last_checked = Some(checked.clone());
                            v.snapshot_loaded = true;
                            if is_pin {
                                v.pin_hash_draft.clear();
                                v.pending_sync_pin = true;
                                v.last_notice = Some(if snap.verification.ctl_verified {
                                    "Saved SHA-256 pin — gnosis_vpn-ctl is verified.".into()
                                } else {
                                    "Updated binary SHA-256 pin.".into()
                                });
                            } else if user_initiated && is_refresh {
                                v.last_notice = Some(manual_refresh_feedback(&snap, &checked));
                            } else if user_initiated {
                                v.last_notice =
                                    Some(format!("Updated Gnosis VPN status at {checked}."));
                            }
                            v.snapshot = Some((snap, managed));
                        }
                        Ok((_, Some((review, id)))) => {
                            v.last_notice = None;
                            v.review(Some(review), id);
                        }
                        _ => {}
                    }
                });
            });
        })
        .detach();
    }

    fn vpn_btn(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        kind: Btn,
        disabled: bool,
        job: Job,
        cx: &Context<Self>,
    ) -> gpui_kit::component::button::Button {
        Btn::of(
            id,
            label,
            kind,
            disabled,
            cx.listener(move |w, _, _, cx| w.vpn_job(job.clone(), true, cx)),
        )
    }

    fn render_vpn_pin_controls(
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

    pub(super) fn panel_gnosis_vpn_view(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, sess, policy) = (panel.state, panel.session, panel.policy);
        let v = &st.gnosis_vpn;
        let mode = self.break_ui_mode(cx);
        let preview = mode != BreakUiMode::Normal;
        let locked = sess.private_locked();
        let busy = v.action_seq.is_some() || locked || preview;
        let refreshing = v.status_seq.is_some();
        if !locked && !preview && !v.snapshot_loaded && !refreshing {
            defer_pf(cx, |this, cx| {
                let need = with_window_state(cx, &this.window_id, |s| {
                    s.active_rail == PrivateFundsRailId::GnosisVpn
                        && !s.gnosis_vpn.snapshot_loaded
                        && s.gnosis_vpn.status_seq.is_none()
                });
                if need {
                    this.vpn_job(Refresh, false, cx);
                }
            });
        }
        let (wid, need_sync, ws_weak) =
            (self.window_id.clone(), v.pending_sync_pin, cx.weak_entity());
        let mount = WindowStore::mount_hook(move |window, cx| {
            let _ = ws_weak.update(cx, |_, cx| {
                ensure_gnosis_pin_input(window, cx, &wid);
                if need_sync {
                    sync_gnosis_pin_input(window, cx, &wid);
                }
            });
        });
        let snap_opt = v.snapshot.as_ref();
        let guide = snap_opt
            .map(|(s, _)| s.verification.install_guide.clone())
            .unwrap_or_else(|| build_install_guide(current_platform_label()));
        let ctl_verified = snap_opt.is_some_and(|(s, _)| s.verification.ctl_verified);
        let ctl_bin = snap_opt
            .and_then(|(s, _)| s.verification.binaries.iter().find(|b| b.role == Role::Ctl));
        let ctl_found = ctl_bin.is_some_and(|b| b.resolved_path.is_some());
        let role = v.role();
        let selected_bin =
            snap_opt.and_then(|(s, _)| s.verification.binaries.iter().find(|b| b.role == role));
        let checked_suffix = v
            .last_checked
            .as_deref()
            .map(|t| format!(" · Last checked {t}"))
            .unwrap_or_default();
        let refresh_btn = self.vpn_btn(
            "vpn-refresh",
            Format::pick(refreshing, "Checking…", "Refresh"),
            Btn::Ghost,
            busy || refreshing,
            Refresh,
            cx,
        );
        let (hdr_badge, hdr_tone, hdr_sub) = if let Some((s, _)) = snap_opt {
            let (lbl, tone) = reachability_label(s.daemon.reachability);
            let msg = s
                .daemon
                .message
                .as_deref()
                .map(clean)
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "Gnosis VPN daemon status checked.".into());
            (lbl, tone, format!("{msg}{checked_suffix}"))
        } else if refreshing {
            (
                "Checking",
                NoticeTone::InfoBlue,
                "Checking local Gnosis VPN binaries and daemon socket…".into(),
            )
        } else {
            (
                "Not checked",
                NoticeTone::Neutral,
                "Click Refresh to check local Gnosis VPN binaries and daemon status.".into(),
            )
        };
        let mut pg = FormPageBuilder::new("gnosis-vpn-panel")
            .gap(12.)
            .standalone(mount, cx);
        if let Some(err) = &v.last_error {
            pg = pg.banner(
                NoticeTone::ErrorRed,
                "Gnosis VPN",
                Some(err.clone().into()),
                cx,
            );
        } else if let Some(note) = &v.last_notice {
            pg = pg.banner(
                NoticeTone::InfoBlue,
                "Gnosis VPN",
                Some(note.clone().into()),
                cx,
            );
        }
        pg = pg.bare_section("gnosis-vpn-status-group", cx).sub(
            "Gnosis VPN (HOPR Mixnet)",
            hdr_sub,
            UiSurface::row_wrap()
                .child(StatusPill::label(hdr_badge, hdr_tone, cx))
                .child(refresh_btn),
            cx,
        );
        if !ctl_verified {
            let mut setup_rows = vec![Row::kv_sub(
                format!("First-Time Setup ({})", guide.platform),
                guide.summary.clone(),
                format!("v{GNOSIS_VPN_LATEST_VERSION}"),
                cx,
            )];
            for (ix, step) in guide.steps.iter().enumerate() {
                let n = ix + 1;
                let cmd = step.command.clone();
                let copy_btn = Btn::of(
                    format!("vpn-step-copy-{n}"),
                    "Copy Command",
                    Btn::Ghost,
                    locked,
                    cx.listener(move |w, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                        w.pf_update(cx, |s| {
                            s.gnosis_vpn.last_error = None;
                            s.gnosis_vpn.last_notice =
                                Some(format!("Copied Step {n} command to clipboard."));
                        });
                    }),
                );
                setup_rows.push(Row::selectable(
                    format!("vpn-step-cmd-{n}"),
                    format!("Step {n} · {}", step.label),
                    step.command.clone(),
                    true,
                    copy_btn,
                    cx,
                ));
            }
            let check_btn = self.vpn_btn(
                "vpn-check-install",
                Format::pick(refreshing, "Checking…", "Check Installation"),
                if ctl_found { Btn::Ghost } else { Btn::Primary },
                busy || refreshing,
                Refresh,
                cx,
            );
            let releases_btn = Btn::act(
                "vpn-open-releases",
                format!("Releases v{GNOSIS_VPN_LATEST_VERSION} ↗"),
                Btn::Ghost,
                cx.listener(|t, _, w, cx| {
                    open_external_url_confirm_dialog(
                        &t.service,
                        t.window_id.clone(),
                        "vpn-open-releases",
                        GNOSIS_VPN_RELEASES_URL.to_owned(),
                        w,
                        cx,
                    );
                }),
            );
            let genesis_btn = Btn::act(
                "vpn-open-genesis",
                "Gnosis VPN Genesis ↗",
                Btn::Ghost,
                cx.listener(|t, _, w, cx| {
                    open_external_url_confirm_dialog(
                        &t.service,
                        t.window_id.clone(),
                        "vpn-open-genesis",
                        GNOSIS_VPN_GENESIS_URL.to_owned(),
                        w,
                        cx,
                    );
                }),
            );
            let step_after_cmds = guide.steps.len() + 1;
            setup_rows.push(Row::sub(
                if guide.native_daemon_supported {
                    "Detect Installed Binaries"
                } else {
                    "Official Gnosis VPN Releases"
                },
                if ctl_found {
                    "gnosis_vpn-ctl detected! Confirm its SHA-256 pin below."
                } else if guide.native_daemon_supported {
                    "After running the installer above, click Check Installation to detect \
                     gnosis_vpn-ctl automatically."
                } else {
                    "Review official macOS/Linux release packages or project documentation."
                },
                UiSurface::row_wrap()
                    .child(check_btn)
                    .child(releases_btn)
                    .child(genesis_btn),
                cx,
            ));
            if guide.native_daemon_supported {
                setup_rows.push(Row::kv_sub(
                    format!("Step {step_after_cmds} · Pin gnosis_vpn-ctl SHA-256"),
                    "Only gnosis_vpn-ctl needs pinning. gnosis_vpn-root runs as root (0750) by \
                     design and does not need a manual pin.",
                    Format::pick(ctl_found, "Ready to pin", "Waiting for install"),
                    cx,
                ));
                setup_rows.extend(self.render_vpn_pin_controls(st, role, selected_bin, busy, cx));
                setup_rows.push(Row::kv_sub(
                    format!(
                        "Step {} · Start Worker & Pick a Sticky Exit",
                        step_after_cmds + 1
                    ),
                    "Once pinned, switch Connections to Normal Web, start your worker, and stick \
                     to one HOPR exit when possible (switching exits spends wxHOPR).",
                    "Next",
                    cx,
                ));
            }
            pg = pg
                .bare_section("gnosis-vpn-setup-group", cx)
                .rows(setup_rows);
        }
        if let Some((s, managed)) = snap_opt {
            let d = &s.daemon;
            let reach = d.reachability;
            let val = |o: &Option<String>| clean(o.as_deref().unwrap_or("—"));
            let exits = sorted_destinations(&d.destinations);
            let sel_id = v.selected_dest.as_str();
            let exit = exits.iter().find(|e| sel_id.is_empty() || e.id == sel_id);
            let dest = exit.map_or(sel_id, |e| e.id.as_str());
            let blocked = !policy.network_allowed || !s.posture.connect_allowed;
            let start = reach == GnosisVpnReachability::WorkerOffline;
            let ready = reach == GnosisVpnReachability::Ready
                && exit.is_some_and(|e| e.ready_to_connect && !e.is_active);
            let run_req = |action, r: Option<&GnosisVpnApprovalReview>, id: Option<String>| {
                let target = r.and_then(|r| r.binding.destination.strip_prefix("gnosis-vpn:hopr:"));
                Execute(Box::new(GnosisVpnActionRequest {
                    action,
                    destination_id: target.map(str::to_owned),
                    keep_alive: r.map(|r| r.keep_alive.clone()),
                    expected_revision: (r.is_some() || id.is_some()).then_some(s.revision),
                    approval_binding: r.map(|r| r.binding.clone()),
                    source_proposal_id: id,
                }))
            };
            if ctl_verified {
                let active = val(&d.connection.destination_id);
                let phase_lbl = format!("{:?}", d.connection.phase);
                let target_lbl = if dest.is_empty() {
                    "Select an exit below".to_owned()
                } else {
                    clean(dest)
                };
                let go = self.vpn_btn(
                    "vpn-go",
                    Format::pick(start, "Start Worker", "Connect…"),
                    Btn::Primary,
                    busy || blocked || (!start && !ready),
                    Prepare(
                        if start { StartWorker } else { Connect },
                        (!start).then(|| dest.into()),
                        None,
                    ),
                    cx,
                );
                let idle = d.connection.phase == GnosisVpnConnectionPhase::Disconnected;
                let no_stop = !s.posture.disconnect_allowed;
                let stop_dis = busy
                    || no_stop
                    || (idle && reach != GnosisVpnReachability::WorkerRestarting && !*managed);
                let stop = self.vpn_btn(
                    "vpn-disconnect",
                    "Disconnect",
                    Btn::Danger,
                    stop_dis,
                    run_req(Disconnect, None, None),
                    cx,
                );
                let mut tunnel_rows = vec![Row::sub(
                    format!("HOPR Tunnel · {phase_lbl}"),
                    format!(
                        "Active: {active} · Selected: {target_lbl}. Switching exits costs wxHOPR \
                         — pick one exit and keep it when possible."
                    ),
                    Btn::pair(go, stop),
                    cx,
                )];
                if let Some((a, r)) = &v.pending_review {
                    let digest = Format::middle_truncate(&r.binding_sha256, 20);
                    let note = format!(
                        "{} · Epoch {} · {digest}",
                        clean(&r.summary),
                        r.binding.policy_epoch
                    );
                    let yes = self.vpn_btn(
                        "vpn-confirm-approval",
                        "Confirm",
                        Btn::Primary,
                        busy || blocked,
                        run_req(*a, Some(r), v.pending_proposal_id.clone()),
                        cx,
                    );
                    let cancel = Btn::of(
                        "vpn-cancel-approval",
                        "Cancel",
                        Btn::Ghost,
                        busy,
                        cx.listener(|w, _, _, c| {
                            w.pf_update(c, |s| s.gnosis_vpn.review(None, None))
                        }),
                    );
                    tunnel_rows.push(Row::sub(
                        "ApprovalBindingV3",
                        note,
                        Btn::pair(yes, cancel),
                        cx,
                    ));
                }
                let pending = cloak_core::gnosis_vpn::GnosisVpnProposalStatus::PendingOwnerApproval;
                for p in s.proposals.iter().filter(|p| p.status == pending).take(3) {
                    let id = p.proposal_id.clone();
                    let rev = if p.action.is_teardown() {
                        self.vpn_btn(
                            format!("vpn-prop-run-{id}"),
                            "Run",
                            Btn::Primary,
                            busy || no_stop,
                            run_req(p.action, None, Some(id.clone())),
                            cx,
                        )
                    } else {
                        self.vpn_btn(
                            format!("vpn-prop-rev-{id}"),
                            "Review",
                            Btn::Primary,
                            busy || blocked,
                            Prepare(p.action, p.destination_id.clone(), Some(id.clone())),
                            cx,
                        )
                    };
                    let dis = self.vpn_btn(
                        format!("vpn-prop-dis-{id}"),
                        "Dismiss",
                        Btn::Ghost,
                        busy,
                        Dismiss(id),
                        cx,
                    );
                    let ttl = format!("Agent · {:?} {}", p.action, val(&p.destination_id));
                    tunnel_rows.push(Row::sub(ttl, clean(&p.rationale), Btn::pair(rev, dis), cx));
                }
                pg = pg
                    .bare_section("gnosis-vpn-tunnel-group", cx)
                    .rows(tunnel_rows);
            }
            let f = &d.funding;
            let balances = match mode {
                BreakUiMode::One => "1 wxHOPR · 1 xDAI · 1 PIX".into(),
                BreakUiMode::WorstCase => "999,999 wxHOPR · 9,999 xDAI · 999,999 PIX".into(),
                _ => format!(
                    "{} · {} · PIX {}",
                    val(&f.safe_wxhopr_display),
                    val(&f.node_xdai_display),
                    val(&f.pix_pool_wxhopr_display)
                ),
            };
            let masked = mask_if_shielded(&balances, st.privacy_shield_hidden);
            let open_safe = Btn::act(
                "vpn-open-safe",
                "Open Safe Vault",
                Btn::Ghost,
                cx.listener(|w, _, win, cx| {
                    w.switch_private_rail(PrivateFundsRailId::NativeSignerDefi, win, cx);
                }),
            );
            pg = pg.bare_section("gnosis-vpn-funding-group", cx).sub(
                "Gnosis Chain Safe & HOPR Funding",
                format!(
                    "Chain 100 · {masked} · Review and sign Gnosis Safe v1.4.1 transactions \
                         manually; Cloak never spends funds automatically."
                ),
                open_safe,
                cx,
            );
            if ctl_verified {
                let toggle_bins = self.state_button(
                    "vpn-toggle-bins",
                    Format::pick(v.show_binaries, "Hide Binaries", "Show Binaries & Pins"),
                    false,
                    |s| s.gnosis_vpn.show_binaries ^= true,
                    cx,
                );
                let mut bin_rows = vec![Row::sub(
                    "Verified Binaries & SHA-256 Pins",
                    "gnosis_vpn-ctl is pinned and verified.",
                    toggle_bins,
                    cx,
                )];
                if v.show_binaries {
                    bin_rows.extend(self.render_vpn_pin_controls(st, role, selected_bin, busy, cx));
                }
                pg = pg.bare_section("gnosis-vpn-bins-group", cx).rows(bin_rows);
            }
        }
        let toggle_exp = self.state_button(
            "vpn-toggle-explainer",
            Format::pick(
                v.show_explainer,
                "Hide Comparison",
                "Compare Tor vs. Mixnet",
            ),
            false,
            |s| s.gnosis_vpn.show_explainer ^= true,
            cx,
        );
        let mut exp_rows = vec![Row::sub(
            "Cloak Tor vs. Gnosis VPN (HOPR Mixnet)",
            "Cloak rotates Tor per transaction for Cloak only. Gnosis VPN tunnels your whole \
             machine through one sticky HOPR exit.",
            toggle_exp,
            cx,
        )];
        if v.show_explainer {
            for row in tor_vs_mixnet_comparison() {
                exp_rows.push(Row::kv_sub(
                    row.dimension,
                    format!(
                        "Cloak Tor: {} · Gnosis VPN: {}",
                        row.cloak_tor, row.gnosis_vpn_hopr
                    ),
                    "Separate",
                    cx,
                ));
            }
        }
        pg.bare_section("gnosis-vpn-explainer-group", cx)
            .rows(exp_rows)
            .finish(cx)
    }
}
