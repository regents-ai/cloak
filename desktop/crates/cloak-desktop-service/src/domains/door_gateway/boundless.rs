use super::*;
use crate::domains::types::{
    CloudActivitySnapshot, CloudBalanceFreshness, CloudRailBalanceItem, CloudRailBalancesSnapshot,
    CloudReceiptSummaryRow, CloudRefundStatus, SPEND_LEDGER_RETENTION_CAP,
};
use crate::domains::workspace_agent::runtime::OffRuntimeServiceHandle;
use chrono::{Duration as ChronoDuration, Utc};
use cloak_core::cloud_usage::{
    ActivityRangeFilter, CloudActivityEvent, CloudFundingKind, CloudUsageStatus,
    build_cloud_spend_analytics,
};
use cloak_core::spend_guard::{SpendReceipt, SpendReceiptStatus, SpendSnapshot};
use serde::Deserialize;
use std::collections::HashMap;
use uuid::Uuid;
use wallet_clear_sign_core::{DisplayLocale, FreshnessStatus};

#[derive(Clone, Deserialize)]
pub struct BoundlessModel {
    pub id: String,
    pub pricing: Option<BoundlessPrice>,
    pub data_retention: Option<String>,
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

    fn has_pending_boundless(&self) -> bool {
        self.can_use_boundless()
            && self.door_state.all_spend_receipts().iter().any(|r| {
                r.boundless.as_ref().is_some_and(|p| {
                    (r.status == SpendReceiptStatus::Ambiguous
                        && !(p.needs_manual_tx && p.debit.is_none()))
                        || p.refund_pending()
                })
            })
    }

    /// A single service owns recovery across every open window. With no pending payments
    /// the worker sleeps on Door events. It can only request read-only transaction evidence.
    fn resume_boundless_payments(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let mut changes = self.door_state.watch_activity();
        self.runtime_handle.spawn(async move {
            loop {
                let Some(rt) = weak.upgrade() else { break };
                if rt.closed.load(Ordering::Acquire) {
                    break;
                }
                let _ = changes.borrow_and_update();
                let pending = rt.has_pending_boundless();
                if pending {
                    let _ = rt.door_state.reconcile_boundless().await;
                    // Consume our own receipt writes before checking if any work remains.
                    let _ = changes.borrow_and_update();
                }
                let still_pending = pending && rt.has_pending_boundless();
                drop(rt);
                if still_pending {
                    tokio::time::sleep(Duration::from_secs(25)).await;
                } else if changes.changed().await.is_err() {
                    break;
                }
            }
        });
    }
}

impl DesktopService {
    /// Only the writable instance does this, before it accepts requests. A later
    /// lock or policy change must not turn a live reservation into a crash recovery.
    pub(crate) fn resume_payments_on_startup(&self) {
        let rt = self.door_rt();
        let spend = rt.door_state.reconcile_boundless_startup();
        let _ = cloak_core::openrouter_credits::OpenRouterCreditJournal::reconcile_startup(
            &self.data_dir(),
        );
        {
            let mut g = self.lock_inner();
            let host = g.ledger.reconcile_startup_operations().map_err(|e| {
                DoorFailure::payment_required("host_ledger_reconcile_failed", e.to_string())
            });
            g.boundless.startup_error = spend.and(host).err();
        }
        rt.resume_boundless_payments();
        rt.resume_zkapi_expiry_guard();
    }

    fn spawn_boundless_door_op<T, F, Fut>(
        &self,
        op: F,
    ) -> smol::channel::Receiver<Result<T, String>>
    where
        T: Send + 'static,
        F: FnOnce(DoorState) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, String>> + Send,
    {
        let (tx, rx) = smol::channel::bounded(1);
        let rt = self.door_rt();
        self.runtime_bridge().spawn(async move {
            let res = if rt.can_use_boundless() {
                op(rt.door_state.clone()).await
            } else {
                Err("Boundless is unavailable in this session.".into())
            };
            let _ = tx.send(res).await;
        });
        rx
    }

    pub fn boundless_models_async(
        &self,
        rail: crate::domains::boundless_sessions::BoundlessRailKind,
    ) -> smol::channel::Receiver<Result<Vec<BoundlessModel>, String>> {
        #[derive(Deserialize)]
        struct Catalog {
            data: Vec<BoundlessModel>,
        }
        self.spawn_boundless_door_op(move |door| async move {
            let bytes = door
                .boundless_models_for(rail.door_route())
                .await
                .map_err(|e| e.message)?;
            serde_json::from_slice::<Catalog>(&bytes)
                .map(|c| c.data)
                .map_err(|_| "Models unavailable.".into())
        })
    }

    /// Side-effect-free read of all retained cloud spend receipts across every provider.
    pub fn cloud_spend_receipts(&self) -> Vec<SpendReceipt> {
        let rt = self.door_rt();
        if self.lock_inner().meta.locked || rt.fixture_mode {
            return Vec::new();
        }
        rt.door_state.all_spend_receipts()
    }

    /// Side-effect-free read of Door's durable spend snapshot, including per-app `app_totals`
    /// and pending holds.
    pub fn door_spend_snapshot(&self) -> SpendSnapshot {
        let rt = self.door_rt();
        if self.lock_inner().meta.locked || rt.fixture_mode {
            return SpendSnapshot::default();
        }
        rt.door_state.spend_snapshot()
    }

    /// Single authoritative all-provider spend, refund, pending, and bounded-retention snapshot
    /// for Cloud Overview, Activity Ledger, and CSV/JSON exports.
    pub fn cloud_activity_snapshot(
        &self,
        range: ActivityRangeFilter,
        provider_filter: Option<&str>,
    ) -> CloudActivitySnapshot {
        let now = Utc::now();
        let all_receipts = self.cloud_spend_receipts();
        let retained_count = all_receipts.len();
        let spend_snap = self.door_spend_snapshot();
        let app_names: HashMap<Uuid, String> = if self.lock_inner().meta.locked {
            HashMap::new()
        } else {
            self.connected_app_rules()
                .0
                .into_iter()
                .map(|app| (app.saved.id, app.saved.name))
                .collect()
        };
        let cutoff = match range {
            ActivityRangeFilter::Today => Some(now - ChronoDuration::hours(24)),
            ActivityRangeFilter::SevenDays => Some(now - ChronoDuration::days(7)),
            ActivityRangeFilter::ThirtyDays => Some(now - ChronoDuration::days(30)),
            ActivityRangeFilter::All => None,
        };
        let filter_norm = provider_filter
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            .map(normalize_cloud_provider_id);
        let mut filtered: Vec<SpendReceipt> = all_receipts
            .into_iter()
            .filter(|r| cutoff.is_none_or(|c| r.timestamp >= c))
            .filter(|r| {
                filter_norm.as_deref().is_none_or(|want| {
                    normalize_cloud_provider_id(&r.provider) == want
                        || r.provider.eq_ignore_ascii_case(want)
                })
            })
            .collect();
        filtered.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then_with(|| b.id.cmp(&a.id)));

        let mut events = Vec::with_capacity(filtered.len());
        let mut rows = Vec::with_capacity(filtered.len());
        let (mut settled_wallet, mut settled_acct, mut settled_diem) = (0u64, 0u64, 0u64);
        let (mut estimated_wallet, mut estimated_acct) = (0u64, 0u64);
        let (mut pending_reserved, mut pending_ambiguous, mut pending_count) = (0u64, 0u64, 0usize);
        let (mut refunded_verified, mut refunded_pending, mut refunded_count) =
            (0u64, 0u64, 0usize);
        let mut failed_or_released_count = 0usize;

        for receipt in &filtered {
            let app_name = receipt
                .app_id
                .and_then(|id| app_names.get(&id))
                .map(String::as_str);
            let event = CloudActivityEvent::from_spend_receipt_with_app_name(receipt, app_name);
            let provider_id = normalize_cloud_provider_id(&receipt.provider);
            let provider_name = cloud_provider_display_name(&provider_id);
            let (refund_status, refunded_micro, pending_refund_micro) =
                if let Some(payment) = &receipt.boundless {
                    if payment.refund.is_some()
                        && let Some(ref rep) = payment.reported_refund
                    {
                        (CloudRefundStatus::Verified, rep.amount_micro_usd, 0)
                    } else if payment.refund_pending()
                        && let Some(ref rep) = payment.reported_refund
                    {
                        (CloudRefundStatus::Pending, 0, rep.amount_micro_usd)
                    } else {
                        (CloudRefundStatus::None, 0, 0)
                    }
                } else {
                    (CloudRefundStatus::None, 0, 0)
                };
            if refund_status != CloudRefundStatus::None {
                refunded_count += 1;
                refunded_verified = refunded_verified.saturating_add(refunded_micro);
                refunded_pending = refunded_pending.saturating_add(pending_refund_micro);
            }
            let is_pending = matches!(
                receipt.status,
                SpendReceiptStatus::Reserved | SpendReceiptStatus::Ambiguous
            ) || (receipt.boundless.is_some()
                && event.status == CloudUsageStatus::Unresolved);
            match receipt.status {
                SpendReceiptStatus::Released | SpendReceiptStatus::Failed => {
                    failed_or_released_count += 1;
                }
                SpendReceiptStatus::Reserved => {
                    pending_count += 1;
                    pending_reserved =
                        pending_reserved.saturating_add(receipt.authorized_max_micro_usd);
                }
                SpendReceiptStatus::Ambiguous => {
                    pending_count += 1;
                    pending_ambiguous =
                        pending_ambiguous.saturating_add(receipt.authorized_max_micro_usd);
                }
                SpendReceiptStatus::Settled => {
                    if is_pending {
                        // The debit is final, but the net price can still change.
                        pending_count += 1;
                        pending_ambiguous = pending_ambiguous.saturating_add(
                            receipt
                                .actual_charge_micro_usd
                                .unwrap_or(receipt.authorized_max_micro_usd),
                        );
                    }
                    let compute = event.compute_value_micro_usd.unwrap_or(0);
                    let diem = event.diem_credits_micro_usd.unwrap_or(0);
                    let acct_usd = event
                        .usd_credits_micro_usd
                        .unwrap_or_else(|| compute.saturating_sub(diem));
                    match event.status {
                        CloudUsageStatus::Settled => match event.funding_kind {
                            CloudFundingKind::WalletPayment => {
                                settled_wallet = settled_wallet.saturating_add(compute);
                            }
                            CloudFundingKind::AccountCredit => {
                                settled_diem = settled_diem.saturating_add(diem);
                                settled_acct = settled_acct.saturating_add(acct_usd);
                            }
                        },
                        CloudUsageStatus::Estimated => match event.funding_kind {
                            CloudFundingKind::WalletPayment => {
                                estimated_wallet = estimated_wallet.saturating_add(compute);
                            }
                            CloudFundingKind::AccountCredit => {
                                estimated_acct = estimated_acct.saturating_add(compute);
                            }
                        },
                        _ => {}
                    }
                }
            }
            rows.push(CloudReceiptSummaryRow {
                event: event.clone(),
                provider_id,
                provider_name,
                authorized_max_micro_usd: receipt.authorized_max_micro_usd,
                actual_charge_micro_usd: receipt.actual_charge_micro_usd,
                network_fee_micro_usd: receipt.network_fee_micro_usd,
                refund_status,
                refunded_micro_usd: refunded_micro,
                pending_refund_micro_usd: pending_refund_micro,
                tx_hash: receipt.tx_hash.clone(),
                is_pending,
            });
            events.push(event);
        }

        let mut analytics = build_cloud_spend_analytics(&events, range, None, now);
        analytics.provider_filter = filter_norm;
        CloudActivitySnapshot {
            analytics,
            events,
            rows,
            settled_wallet_micro_usd: settled_wallet,
            settled_account_credits_micro_usd: settled_acct,
            settled_diem_credits_micro_usd: settled_diem,
            estimated_wallet_micro_usd: estimated_wallet,
            estimated_account_credits_micro_usd: estimated_acct,
            pending_reserved_micro_usd: pending_reserved,
            pending_ambiguous_micro_usd: pending_ambiguous,
            pending_count,
            refunded_verified_micro_usd: refunded_verified,
            refunded_pending_micro_usd: refunded_pending,
            refunded_count,
            failed_or_released_count,
            retained_count,
            retention_cap: SPEND_LEDGER_RETENTION_CAP,
            ledger_corrupted: spend_snap.corruption.is_some(),
            ledger_corruption_reason: spend_snap.corruption.map(|c| c.reason),
        }
    }

    /// Side-effect-free live balance projection strictly separating self-custodial wallet rails
    /// from provider account credit buckets. Never fabricates balances.
    pub fn cloud_rail_balances(&self) -> CloudRailBalancesSnapshot {
        let (locked, fixture_mode, positions) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return CloudRailBalancesSnapshot {
                    wallet_rails: Vec::new(),
                    account_credit_rails: Vec::new(),
                    wallet_total_micro_usd: None,
                    account_credits_total_micro_usd: None,
                    sync_note: Some("Unlock Cloak to inspect live cloud rail balances.".into()),
                };
            }
            let pos = g.ledger.list_positions().unwrap_or_default();
            (false, g.fixture_mode, pos)
        };
        if locked || fixture_mode {
            return CloudRailBalancesSnapshot {
                wallet_rails: Vec::new(),
                account_credit_rails: Vec::new(),
                wallet_total_micro_usd: None,
                account_credits_total_micro_usd: None,
                sync_note: Some("Live cloud balances are unavailable in this session.".into()),
            };
        }
        let mut wallet_rails = Vec::new();
        let mut wallet_total: Option<u64> = None;
        for pos in positions {
            let symbol = pos
                .observed
                .display_symbol
                .clone()
                .unwrap_or_else(|| pos.observed.asset_id.clone());
            let amount_display = pos
                .observed
                .format_with_unit(DisplayLocale::EnUs)
                .unwrap_or_else(|_| format!("{} {symbol}", pos.observed.atomic_decimal));
            let (freshness, freshness_note) = match &pos.freshness {
                FreshnessStatus::Fresh => (CloudBalanceFreshness::Live, None),
                FreshnessStatus::Stale { reason } => {
                    (CloudBalanceFreshness::Stale, Some(reason.clone()))
                }
                FreshnessStatus::Unavailable { reason } => {
                    (CloudBalanceFreshness::Unavailable, Some(reason.clone()))
                }
            };
            let amount_micro_usd = position_micro_usd(&pos);
            if let Some(micro) = amount_micro_usd {
                wallet_total = Some(wallet_total.unwrap_or(0).saturating_add(micro));
            }
            let reserved_display = pos
                .total_unresolved_holds()
                .ok()
                .filter(|v| !v.is_zero())
                .and_then(|v| {
                    let hold = wallet_clear_sign_core::AssetAmount::from_u256(
                        pos.observed.chain_ref.clone(),
                        pos.observed.asset_id.clone(),
                        pos.observed.display_symbol.clone(),
                        v,
                        pos.observed.decimals,
                        pos.observed.precision,
                    );
                    hold.format_with_unit(DisplayLocale::EnUs).ok()
                });
            let mut note = pos.observed_source.clone();
            if let Some(extra) = freshness_note {
                if !note.is_empty() {
                    note.push_str(" · ");
                }
                note.push_str(&extra);
            }
            let rail_name = chain_ref_display_name(&pos.observed.chain_ref);
            wallet_rails.push(CloudRailBalanceItem {
                rail_id: format!("{}:{}", pos.account_id, pos.observed.asset_id),
                rail_name,
                asset_label: symbol,
                amount_display,
                amount_micro_usd,
                reserved_display,
                note,
                funding_kind: CloudFundingKind::WalletPayment,
                separate_from_wallet: false,
                freshness,
            });
        }
        let cfg = self.door_rt().door_state.config();
        if let Some(exp) = cfg.deposit_expires {
            let now_unix = Utc::now().timestamp().max(0) as u64;
            let status = zkapi::format_zkapi_expiry_short(exp, now_unix);
            let date_suffix = zkapi::format_zkapi_expiry_date(exp)
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            let note = if exp <= now_unix {
                format!(
                    "Deposit expired{date_suffix}. Open Anon Inference to check status or withdraw."
                )
            } else if cfg.auto_withdraw_before_expiry {
                format!(
                    "Tor only{date_suffix} · Auto-withdraw 3 days before expiry. Keep Cloak and zkAPI running."
                )
            } else {
                format!("Tor only{date_suffix} · Auto-withdraw off. Withdraw before expiry.")
            };
            wallet_rails.push(CloudRailBalanceItem {
                rail_id: "zkapi:eth-deposit".into(),
                rail_name: "Anon Inference (zkAPI)".into(),
                asset_label: "ETH".into(),
                amount_display: status,
                amount_micro_usd: None,
                reserved_display: None,
                note,
                funding_kind: CloudFundingKind::WalletPayment,
                separate_from_wallet: false,
                freshness: CloudBalanceFreshness::Cached,
            });
        }
        let account_credit_rails = Vec::new();
        let sync_note = if wallet_rails.is_empty() && account_credit_rails.is_empty() {
            Some(
                "No live wallet positions or provider account credits synced yet. Connect a \
                 self-custodial rail or refresh a provider account to inspect balances."
                    .into(),
            )
        } else {
            None
        };
        CloudRailBalancesSnapshot {
            wallet_rails,
            account_credit_rails,
            wallet_total_micro_usd: wallet_total,
            account_credits_total_micro_usd: None,
            sync_note,
        }
    }

    pub fn boundless_activity(&self) -> Vec<SpendReceipt> {
        self.cloud_spend_receipts()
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

    fn spawn_blocking_boundless_op<T: Send + 'static>(
        &self,
        op: impl FnOnce(&DesktopService) -> T + Send + 'static,
    ) -> smol::channel::Receiver<T> {
        let (tx, rx) = smol::channel::bounded(1);
        let svc = OffRuntimeServiceHandle::new(self.clone());
        self.runtime_bridge().handle().spawn_blocking(move || {
            let _ = tx.send_blocking(op(svc.get()));
        });
        rx
    }

    pub fn export_boundless_wallet_private_key(
        &self,
    ) -> smol::channel::Receiver<Result<(String, cloak_core::credentials::WalletSigningKey), String>>
    {
        self.spawn_blocking_boundless_op(
            DesktopService::export_boundless_wallet_private_key_blocking,
        )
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
        if store
            .connected_address(cloak_core::vault::WalletKind::Tempo)
            .as_ref()
            != Some(&address)
        {
            return Err("Use Wallets to back up the connected account.".into());
        }
        let key = store
            .wallet_signing_key_for_kind(cloak_core::vault::WalletKind::Tempo)
            .ok_or_else(|| "Boundless wallet private key is unavailable.".to_owned())?;
        Ok((address, key))
    }

    pub fn reconcile_boundless_now(&self) -> smol::channel::Receiver<Result<usize, String>> {
        self.spawn_boundless_door_op(|door| async move {
            door.reconcile_boundless().await.map_err(|e| e.message)
        })
    }

    pub fn reconcile_boundless_tx(
        &self,
        id: Uuid,
        tx_hash: String,
    ) -> smol::channel::Receiver<Result<(), String>> {
        self.spawn_boundless_door_op(move |door| async move {
            door.reconcile_boundless_tx(id, &tx_hash)
                .await
                .map_err(|e| e.message)
        })
    }

    /// Every payment needs its own Pay action. A recent owner check is reusable only
    /// for native Chat with the same payer. Apps always require fresh verification.
    pub fn answer_boundless_with_cap(
        &self,
        id: Uuid,
        approve: bool,
        task_cap_micro_usd: Option<u64>,
    ) -> smol::channel::Receiver<Result<(), String>> {
        self.spawn_blocking_boundless_op(move |svc| {
            svc.finish_boundless_review(id, approve, task_cap_micro_usd)
        })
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

fn normalize_cloud_provider_id(raw: &str) -> String {
    let low = raw.trim().to_ascii_lowercase();
    if low.contains("venice") {
        "venice".into()
    } else if low.contains("boundless") || low.contains("tempo") {
        "boundless".into()
    } else if low.contains("near") {
        "near".into()
    } else if low.contains("zkapi") || low.contains("anon") {
        "zkapi".into()
    } else if low.contains("surplus") {
        "surplus".into()
    } else if low.contains("prime") {
        "prime_inference".into()
    } else if low.contains("openrouter") {
        "openrouter".into()
    } else if low.contains("engy") {
        "engy".into()
    } else if low.contains("deepinfra") {
        "deepinfra".into()
    } else if low.contains("akash") {
        "akashml".into()
    } else if low.contains("dolphin") || low.contains("dphn") {
        "dolphin".into()
    } else if low.contains("fireworks") {
        "fireworks".into()
    } else if low.contains("fluence") {
        "fluence".into()
    } else if low.contains("offrouter") {
        "offrouter".into()
    } else if low.contains("lutheos") {
        "lutheos".into()
    } else if low.contains("morph") {
        "morph".into()
    } else if low.contains("malibu") {
        "malibu".into()
    } else if low.contains("chutes") {
        "chutes".into()
    } else if low.contains("phala") {
        "phala".into()
    } else if low.contains("pearl") {
        "pearl".into()
    } else if low.contains("gray") {
        "gray".into()
    } else if low.contains("orbio") {
        "orbio".into()
    } else if low.contains("opengradient") {
        "opengradient".into()
    } else if low.contains("antseed") {
        "antseed".into()
    } else if low.contains("blackthorn") {
        "blackthorn".into()
    } else {
        low
    }
}

fn cloud_provider_display_name(provider_id: &str) -> String {
    match provider_id {
        "venice" => "Venice",
        "boundless" => "Boundless",
        "near" => "NEAR AI",
        "zkapi" => "Anon Inference",
        "surplus" => "Surplus",
        "prime_inference" => "Prime Intellect",
        "openrouter" => "OpenRouter",
        "engy" => "Engy",
        "deepinfra" => "DeepInfra",
        "akashml" => "AkashML",
        "dolphin" => "Dolphin",
        "fireworks" => "Fireworks",
        "fluence" => "Fluence",
        "offrouter" => "OffRouter",
        "lutheos" => "Lutheos",
        "morph" => "Morph",
        "malibu" => "Malibu",
        "chutes" => "Chutes",
        "phala" => "Phala",
        "pearl" => "Pearl",
        "gray" => "Gray.ai",
        "orbio" => "Orbio",
        "opengradient" => "OpenGradient",
        "antseed" => "Antseed",
        "blackthorn" => "Blackthorn",
        other => other,
    }
    .into()
}

fn chain_ref_display_name(chain_ref: &str) -> String {
    match chain_ref {
        "eip155:1" => "Ethereum".into(),
        "eip155:8453" => "Base Mainnet".into(),
        "eip155:84532" => "Base Sepolia".into(),
        "eip155:4217" => "Tempo".into(),
        "eip155:42431" => "Tempo Testnet".into(),
        "eip155:5042" => "Arc".into(),
        other => other.into(),
    }
}

impl CloudRailBalancesSnapshot {
    /// A menu-bar total uses the same quotes as Cloud without reading the ledger
    /// again. Omit partial totals and never count shielded or role-isolated funds.
    pub fn public_wallet_total(positions: &[wallet_clear_sign_core::Position]) -> Option<u64> {
        let mut amounts = positions
            .iter()
            .filter(|p| p.privacy_context == wallet_clear_sign_core::PrivacyContext::Public)
            .map(position_micro_usd);
        let first = amounts.next()??;
        amounts.try_fold(first, |sum, value| sum.checked_add(value?))
    }
}

fn position_micro_usd(pos: &wallet_clear_sign_core::Position) -> Option<u64> {
    if pos.freshness != FreshnessStatus::Fresh {
        return None;
    }
    let sym = pos
        .observed
        .display_symbol
        .as_deref()
        .unwrap_or("")
        .to_ascii_uppercase();
    if matches!(sym.as_str(), "USDC" | "USDC.E" | "USDT" | "USD") && pos.observed.decimals == 6 {
        return pos.observed.atomic_decimal.parse::<u64>().ok();
    }
    let val = pos.valuation.as_ref().filter(|v| v.fresh)?;
    let atomic: u128 = pos.observed.atomic_decimal.parse().ok()?;
    let scale = 10u128.checked_pow(u32::from(pos.observed.decimals))?;
    let micro = atomic
        .checked_mul(u128::from(val.micro_usd_per_unit))?
        .checked_div(scale)?;
    u64::try_from(micro).ok()
}
