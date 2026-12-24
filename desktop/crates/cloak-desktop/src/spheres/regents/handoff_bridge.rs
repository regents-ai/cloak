//! Thin GPUI UI-state wrapper around `cloak_pack_regents_network::handoff`.
//!
//! Pure UI glue only — zero `std::fs`, zero `Command`, zero `UdpSocket`, zero threads.

use std::collections::BTreeSet;
use std::sync::Arc;

use cloak_desktop_service::DesktopService;
pub(crate) use cloak_pack_regents_network::handoff::{
    AztecSummaryInput, CompanionInviteData, CompanionItem, CompanionPairedDevice, GuardianStatus,
    HandoffBridge, HandoffWireStatus, wallets_summary_payload,
};
use cloak_ui_kit::QrMatrix;
use gpui_kit::Task;
use serde_json::json;

#[derive(Debug, Clone)]
pub(crate) struct CompanionInvite {
    pub data: CompanionInviteData,
    pub qr_matrix: Option<Arc<QrMatrix>>,
}

impl CompanionInvite {
    pub fn refresh_expiry(&mut self, now: i64) -> bool {
        let live = now < self.data.expires_at_unix;
        if !live {
            self.qr_matrix = None;
        }
        live
    }
}

#[derive(Default)]
pub(crate) struct CompanionSession {
    pub fingerprint: Option<String>,
    pub paired_device: Option<String>,
    pub devices: Vec<CompanionPairedDevice>,
    pub inbox: Vec<CompanionItem>,
    pub approvals: Vec<CompanionItem>,
    pub guardian: GuardianStatus,
    pub pending_device: Option<String>,
    pub pending_request_id: Option<String>,
    pub invite: Option<CompanionInvite>,
    pub invite_deadline: Option<i64>,
    pub lan_origin: Option<String>,
    pub tailscale_origin: Option<String>,
}

pub(crate) struct CompanionUiState {
    pub bridge: Arc<HandoffBridge>,
    pub gen_id: u64,
    pub available: bool,
    pub data: CompanionSession,
    pub revoked: BTreeSet<String>,
    pub cancelled: BTreeSet<String>,
    #[cfg(feature = "pack-private-crypto")]
    pub guardian_input: Option<gpui_kit::Entity<gpui_kit::component::input::InputState>>,
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    pub task: Option<Task<()>>,
    pub task_requires_online: bool,
    pub poll_task: Option<Task<()>>,
    pub callback_task: Option<(u64, Task<()>)>,
}

impl CompanionUiState {
    pub fn new(service: &DesktopService) -> Self {
        let bridge = HandoffBridge::new(service.data_dir(), service.is_fixture_mode());
        Self {
            available: bridge.available(),
            bridge,
            gen_id: 1,
            data: CompanionSession::default(),
            revoked: BTreeSet::new(),
            cancelled: BTreeSet::new(),
            #[cfg(feature = "pack-private-crypto")]
            guardian_input: None,
            busy: None,
            error: None,
            task: None,
            task_requires_online: false,
            poll_task: None,
            callback_task: None,
        }
    }

    pub fn clear_invite(&mut self) {
        self.poll_task = None;
        self.data.invite = None;
    }

    pub fn needs_teardown(&self, locked: bool) -> bool {
        self.data.invite.is_some()
            || self.data.pending_device.is_some()
            || ((locked || self.task_requires_online)
                && (self.busy.is_some() || self.task.is_some()))
            || self.poll_task.is_some()
            || self.callback_task.is_some()
            || self.bridge.is_running()
    }

    pub fn dismiss_guardian(&mut self) {
        #[cfg(feature = "pack-private-crypto")]
        {
            self.guardian_input = None;
        }
        if self.data.guardian == GuardianStatus::ConfirmClear {
            self.data.guardian = GuardianStatus::Staged;
        }
    }

    pub fn pause(&mut self) {
        self.dismiss_guardian();
        self.gen_id = self.gen_id.saturating_add(1);
        self.task = None;
        self.poll_task = None;
        self.callback_task = None;
        self.busy = None;
    }

    pub fn teardown(&mut self) {
        self.pause();
        self.data = CompanionSession::default();
        self.bridge.shutdown_async();
    }

    pub fn apply_wire(&mut self, mut wire: HandoffWireStatus) {
        let id = wire.request_id.as_deref().unwrap_or_default();
        let legacy = wire
            .name
            .filter(|_| wire.devices.is_empty() && !self.revoked.contains(id));
        wire.devices.retain(|d| !self.revoked.contains(&d.id));
        self.data.paired_device = wire.devices.first().map(|d| d.name.clone()).or(legacy);
        self.data.devices = wire.devices;
        self.data.inbox = wire.inbox;
        wire.approvals
            .retain(|a| a.status == "pending" && !self.cancelled.contains(&a.id));
        self.data.approvals = wire.approvals;
        self.data.pending_device = wire.pending.filter(|_| {
            self.data
                .invite_deadline
                .is_none_or(|end| chrono::Utc::now().timestamp() < end)
        });
        self.data.pending_request_id = self.data.pending_device.as_ref().and(wire.request_id);
        if let Some(ts) = wire.tailscale_origin.filter(|s| !s.trim().is_empty()) {
            self.data.tailscale_origin = Some(ts);
        }
        if !wire.has_guardian_bundle {
            self.data.guardian = GuardianStatus::Empty;
        } else if self.data.guardian != GuardianStatus::ConfirmClear {
            self.data.guardian = GuardianStatus::Staged;
        }
    }
}

pub(crate) fn drain_companion_callbacks(
    bridge: &Arc<HandoffBridge>,
    ep: u64,
    service: &DesktopService,
) -> usize {
    bridge.drain_companion_callbacks(ep, |req, fp| match req.operation.as_str() {
        "aztec-handoffs-list"
        | "aztec-handoff-get"
        | "aztec-handoff-create"
        | "aztec-handoff-proof" => {
            let (c, b) = service.handle_companion_aztec_request(
                &req.operation,
                req.aztec_session_id.as_deref(),
                req.raw_payload.as_ref(),
                fp,
            );
            (c, Some(b))
        }
        "wallets-summary" => {
            let az = service.aztec_companion_summary();
            let snap = service.snapshot().ok();
            let input = AztecSummaryInput {
                status: az.status,
                network: az.network,
                is_preview_network: az.is_preview_network,
                pxe_ready: az.pxe_ready,
                tor_posture: az.tor_posture,
                revolut_rail_enabled: az.revolut_rail_enabled,
                pending_handoff_count: az.pending_handoff_count,
            };
            let payload = wallets_summary_payload(
                snap.as_ref().map(|s| s.security_profile),
                snap.as_ref().is_some_and(|s| s.tor_available),
                &input,
            );
            (200, serde_json::to_vec(&payload).ok())
        }
        _ => (
            501,
            serde_json::to_vec(
                &json!({ "error": "unsupported_operation", "operation": req.operation }),
            )
            .ok(),
        ),
    })
}
