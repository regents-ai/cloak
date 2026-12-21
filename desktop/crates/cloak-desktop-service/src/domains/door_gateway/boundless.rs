use super::*;
use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use chrono::Utc;
use cloak_core::spend_guard::{SpendReceipt, SpendReceiptStatus};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Clone, Deserialize)]
pub struct BoundlessModel {
    pub id: String,
    pub pricing: Option<BoundlessPrice>,
}
#[derive(Clone, Deserialize)]
pub struct BoundlessPrice {
    pub input: f64,
    pub output: f64,
}

impl DoorGatewayRuntime {
    fn can_use_boundless(&self) -> bool {
        if self.closed.load(Ordering::Acquire)
            || self.fixture_mode
            || self.has_external_readonly_host
            || self
                .inner_weak
                .upgrade()
                .is_none_or(|inner| lock_unpoison(&inner).meta.locked)
        {
            return false;
        }
        let st = lock_unpoison(&self.state);
        !st.offline && !st.suspended_by_lock && st.security_profile == SecurityProfile::PrivateCloud
    }

    /// A single service owns recovery across every open window. With no pending payments
    /// the worker sleeps on Door events. It can only request read-only transaction evidence.
    pub(super) fn resume_boundless_payments(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let mut changes = self.door_state.watch_activity();
        self.runtime_handle.spawn(async move {
            loop {
                let Some(rt) = weak.upgrade() else { break };
                if rt.closed.load(Ordering::Acquire) {
                    break;
                }
                let pending = rt.can_use_boundless()
                    && rt.door_state.all_spend_receipts().iter().any(|r| {
                        r.boundless.as_ref().is_some_and(|p| {
                            (r.status == SpendReceiptStatus::Ambiguous
                                && !(p.needs_manual_tx && p.debit.is_none()))
                                || p.refund_pending()
                        })
                    });
                if pending {
                    let _ = rt.door_state.reconcile_boundless().await;
                }
                drop(rt);
                if pending {
                    tokio::time::sleep(Duration::from_secs(25)).await;
                } else if changes.changed().await.is_err() {
                    break;
                }
            }
        });
    }
}

impl DesktopService {
    pub fn boundless_models_async(
        &self,
    ) -> smol::channel::Receiver<Result<Vec<BoundlessModel>, String>> {
        #[derive(Deserialize)]
        struct Catalog {
            data: Vec<BoundlessModel>,
        }
        let (tx, rx) = smol::channel::bounded(1);
        let rt = self.door_rt();
        self.runtime_bridge().spawn(async move {
            let result = if rt.can_use_boundless() {
                rt.door_state
                    .boundless_models()
                    .await
                    .map_err(|e| e.message)
                    .and_then(|bytes| {
                        serde_json::from_slice::<Catalog>(&bytes)
                            .map(|c| c.data)
                            .map_err(|_| "Models unavailable.".into())
                    })
            } else {
                Err("Boundless is unavailable in this session.".into())
            };
            let _ = tx.send(result).await;
        });
        rx
    }

    pub fn boundless_activity(&self) -> Vec<SpendReceipt> {
        let rt = self.door_rt();
        if self.lock_inner().meta.locked || rt.fixture_mode {
            return Vec::new();
        }
        rt.door_state
            .all_spend_receipts()
            .into_iter()
            .filter(|r| r.boundless.is_some())
            .collect()
    }

    pub fn boundless_review(&self) -> Option<Arc<BoundlessReview>> {
        let rt = self.door_rt();
        if !rt.can_use_boundless() {
            return None;
        }
        rt.door_state.boundless_review()
    }

    pub fn boundless_task_sessions(&self) -> Vec<cloak_door::BoundlessTaskSession> {
        let rt = self.door_rt();
        if !rt.can_use_boundless() {
            return Vec::new();
        }
        rt.door_state.boundless_task_sessions()
    }

    pub fn revoke_boundless_task_session(&self, app_id: Uuid) {
        self.door_rt()
            .door_state
            .revoke_boundless_task_session(app_id);
    }

    pub fn export_boundless_wallet_private_key(
        &self,
    ) -> smol::channel::Receiver<Result<(String, cloak_core::credentials::WalletSigningKey), String>>
    {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().handle().spawn_blocking(move || {
            let result = svc.get().export_boundless_wallet_private_key_blocking();
            let _ = tx.send_blocking(result);
        });
        rx
    }

    fn export_boundless_wallet_private_key_blocking(
        &self,
    ) -> Result<(String, cloak_core::credentials::WalletSigningKey), String> {
        let rt = self.door_rt();
        if rt.closed.load(Ordering::Acquire) || rt.fixture_mode || rt.has_external_readonly_host {
            return Err("Boundless wallet export is unavailable in this session.".into());
        }
        let generation = {
            let g = self.lock_inner();
            if g.meta.locked {
                return Err("Unlock Cloak to export your Boundless wallet key.".into());
            }
            g.meta.service_generation
        };
        let data_dir = self.data_dir();
        let evidence = self
            .request_owner_presence("Export your Boundless wallet private key", generation)
            .map_err(|_| "Verification cancelled.".to_owned())?;
        {
            let mut g = self.lock_inner();
            if g.meta.locked
                || !self.presence_authorized(&g, &evidence)
                || !g.pending_presence_nonces.remove(&evidence.nonce)
            {
                return Err("Verification expired or cancelled.".into());
            }
        }
        let cred_path = data_dir.join("credentials.enc");
        let store = cloak_core::credentials::EncryptedCredentialStore::open(
            &cred_path,
            cloak_core::storage::SecretStore::new(&data_dir),
        )
        .map_err(|e| format!("Could not open wallet store: {e}"))?;
        let address = store
            .wallet_address_for_kind(cloak_core::vault::WalletKind::Tempo)
            .map(str::to_owned)
            .ok_or_else(|| "No Boundless wallet found yet.".to_owned())?;
        let key = store
            .wallet_signing_key_for_kind(cloak_core::vault::WalletKind::Tempo)
            .ok_or_else(|| "Boundless wallet private key is unavailable.".to_owned())?;
        Ok((address, key))
    }

    pub fn reconcile_boundless_now(&self) -> smol::channel::Receiver<Result<usize, String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let rt = self.door_rt();
        self.runtime_bridge().spawn(async move {
            let res = if rt.can_use_boundless() {
                rt.door_state
                    .reconcile_boundless()
                    .await
                    .map_err(|e| e.message)
            } else {
                Err("Boundless is unavailable in this session.".into())
            };
            let _ = tx.send(res).await;
        });
        rx
    }

    pub fn reconcile_boundless_tx(
        &self,
        id: Uuid,
        tx_hash: String,
    ) -> smol::channel::Receiver<Result<(), String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let rt = self.door_rt();
        self.runtime_bridge().spawn(async move {
            let res = if rt.can_use_boundless() {
                rt.door_state
                    .reconcile_boundless_tx(id, &tx_hash)
                    .await
                    .map_err(|e| e.message)
            } else {
                Err("Boundless is unavailable in this session.".into())
            };
            let _ = tx.send(res).await;
        });
        rx
    }

    /// Every payment needs its own Pay action. A recent owner check is reusable only
    /// for native Chat with the same payer. Apps always require fresh verification.
    pub fn answer_boundless(
        &self,
        id: Uuid,
        approve: bool,
    ) -> smol::channel::Receiver<Result<(), String>> {
        self.answer_boundless_with_cap(id, approve, None)
    }

    pub fn answer_boundless_with_cap(
        &self,
        id: Uuid,
        approve: bool,
        task_cap_micro_usd: Option<u64>,
    ) -> smol::channel::Receiver<Result<(), String>> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().handle().spawn_blocking(move || {
            let result = svc
                .get()
                .finish_boundless_review(id, approve, task_cap_micro_usd);
            let _ = tx.send_blocking(result);
        });
        rx
    }

    fn finish_boundless_review(
        &self,
        id: Uuid,
        approve: bool,
        task_cap_micro_usd: Option<u64>,
    ) -> Result<(), String> {
        let rt = self.door_rt();
        let stale = "Review expired.";
        let view = self
            .boundless_review()
            .filter(|v| v.id == id)
            .ok_or(stale)?;
        if approve
            && let BoundlessReviewStep::Pay {
                upfront, expires, ..
            } = view.step
        {
            let (generation, recent) = {
                let g = self.lock_inner();
                (
                    g.meta.service_generation,
                    view.app_name.is_none()
                        && g.boundless_verified
                            .as_ref()
                            .is_some_and(|(address, time)| {
                                address == &view.payer && time.elapsed() < Duration::from_secs(3600)
                            }),
                )
            };
            if !recent {
                let prompt = if let Some(cap) = task_cap_micro_usd {
                    format!(
                        "Approve 1-hour Boundless budget up to {} USDC on Base",
                        cloak_core::spend_guard::format_micro_usd(cap).trim_start_matches('$')
                    )
                } else {
                    format!(
                        "Pay Boundless {} USDC on Base",
                        cloak_core::spend_guard::format_micro_usd(upfront).trim_start_matches('$')
                    )
                };
                let evidence = self
                    .request_owner_presence(&prompt, generation)
                    .map_err(|_| "Verification cancelled.")?;
                let mut g = self.lock_inner();
                if g.meta.locked
                    || !self.presence_authorized(&g, &evidence)
                    || !g.pending_presence_nonces.remove(&evidence.nonce)
                    || Utc::now().timestamp() as u64 >= expires
                    || !rt.door_state.boundless_review().is_some_and(|v| v.id == id)
                {
                    return Err(stale.into());
                }
                if view.app_name.is_none() {
                    g.boundless_verified = Some((view.payer.clone(), Instant::now()));
                }
            }
        }
        let choice = if !approve {
            cloak_door::BoundlessApprovalChoice::Cancel
        } else if let Some(cap_micro_usd) = task_cap_micro_usd {
            cloak_door::BoundlessApprovalChoice::ApproveTaskSession { cap_micro_usd }
        } else {
            cloak_door::BoundlessApprovalChoice::ApproveOnce
        };
        if !rt.can_use_boundless() || !rt.door_state.answer_boundless_review_choice(id, choice) {
            return Err(stale.into());
        }
        Ok(())
    }
}
