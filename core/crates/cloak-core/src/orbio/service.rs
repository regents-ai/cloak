//! Unified cross-platform [`OrbioService`] coordinating OAuth 2.1, attested Incognito
//! private text, 737-model Standard Gateway discovery, Hosted Tools, and Managed Infra.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    AMBIGUOUS_CHARGE_NOTICE, ORBIO_API_V1_BASE, OrbioAccountKeyInfo, OrbioConnectionStatus,
    OrbioError, OrbioGatewayModel, OrbioInfraCallRequest, OrbioInfraCallResult,
    OrbioInfraToolSpec, OrbioPendingOAuth, OrbioPrivateModel, OrbioPrivateTextRequest,
    OrbioPrivateTextResult, OrbioProgressStage, OrbioServingProvider, OrbioSuiteStatus,
    OrbioToolCallRequest, OrbioToolCallResult, OrbioToolSpec, OrbioVerificationOutcome,
    OrbioVerificationReceipt,
    broker::{ORBIO_BROKER_SENTINEL_TOKEN, OrbioNetworkBroker, WorkerHttpRequest},
    infra, oauth::OrbioOAuthManager, policy, tools,
    worker::{SandboxedOrbioWorker, locate_incognito_worker},
};
use crate::{
    provider_registry::ProviderId,
    security_profile::SecurityProfile,
    spend_guard::{SpendDecision, SpendFundingKind, SpendLedger, SpendPolicy, SpendQuote},
    state::sha256,
    storage::write_owner_only_atomically,
    task_grant::{CostStatus, OperationJournal, OperationState},
};

const RECEIPTS_FILENAME: &str = "orbio-receipts.json";
const JOURNAL_FILENAME: &str = "orbio-operations.json";
const MAX_STORED_RECEIPTS: usize = 60;

pub struct OrbioService {
    data_dir: PathBuf,
    oauth: OrbioOAuthManager,
    broker: OrbioNetworkBroker,
    api_v1_base: String,
    node_bin_override: Option<PathBuf>,
    worker_script_override: Option<PathBuf>,
    journal: Mutex<OperationJournal>,
    receipts: Mutex<Vec<OrbioVerificationReceipt>>,
    cancelled_ops: Arc<Mutex<BTreeSet<Uuid>>>,
}

impl OrbioService {
    pub fn new(data_dir: PathBuf, tor_socks_proxy: Option<String>) -> Self {
        let receipts_path = data_dir.join(RECEIPTS_FILENAME);
        let loaded_receipts: Vec<OrbioVerificationReceipt> = fs::read(&receipts_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let journal = OperationJournal::open(data_dir.join(JOURNAL_FILENAME));
        Self {
            oauth: OrbioOAuthManager::new(data_dir.clone()),
            broker: OrbioNetworkBroker::new(tor_socks_proxy),
            api_v1_base: ORBIO_API_V1_BASE.to_string(),
            data_dir,
            node_bin_override: None,
            worker_script_override: None,
            journal: Mutex::new(journal),
            receipts: Mutex::new(loaded_receipts),
            cancelled_ops: Arc::new(Mutex::new(BTreeSet::new())),
        }
    }

    pub fn with_worker_paths(mut self, node_bin: Option<PathBuf>, worker_script: Option<PathBuf>) -> Self {
        self.node_bin_override = node_bin;
        self.worker_script_override = worker_script;
        self
    }

    pub fn oauth(&self) -> &OrbioOAuthManager { &self.oauth }
    pub fn broker(&self) -> &OrbioNetworkBroker { &self.broker }

    fn resolved_worker_paths(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        let (found_node, found_script) = locate_incognito_worker(&self.data_dir);
        (
            self.node_bin_override.clone().or(found_node),
            self.worker_script_override.clone().or(found_script),
        )
    }

    pub fn suite_status(&self, profile: SecurityProfile) -> OrbioSuiteStatus {
        let (node, script) = self.resolved_worker_paths();
        let (worker_ready, worker_detail) = match (node, script) {
            (Some(n), Some(s)) => (true, format!("Pinned Node ({}) + worker ({})", n.display(), s.display())),
            (None, _) => (false, "Install Orbio Incognito runtime pack (Node >=22.15) to run attested private text.".into()),
            (_, None) => (false, "Pinned Orbio Incognito worker script not installed yet.".into()),
        };
        let unresolved_operations = self
            .journal
            .lock()
            .map(|j| {
                j.records()
                    .iter()
                    .filter(|r| r.state == OperationState::OutcomeUnknown || r.cost_status == CostStatus::CostPending)
                    .count()
            })
            .unwrap_or(0);
        OrbioSuiteStatus {
            connection: self.oauth.status(profile),
            incognito_worker_ready: worker_ready,
            incognito_worker_detail: worker_detail,
            tor_qualified: self.broker.tor_qualified(),
            recent_receipts: self.recent_receipts(),
            unresolved_operations,
        }
    }

    pub fn recent_receipts(&self) -> Vec<OrbioVerificationReceipt> {
        self.receipts.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn record_receipt(&self, receipt: OrbioVerificationReceipt) {
        if let Ok(mut g) = self.receipts.lock() {
            g.insert(0, receipt);
            g.truncate(MAX_STORED_RECEIPTS);
            if let Ok(bytes) = serde_json::to_vec_pretty(&*g) {
                let _ = write_owner_only_atomically(&self.data_dir.join(RECEIPTS_FILENAME), &bytes);
            }
        }
    }

    pub async fn start_oauth(
        &self,
        profile: SecurityProfile,
        redirect_uri: &str,
        extra_scopes: &[String],
    ) -> Result<OrbioPendingOAuth, OrbioError> {
        self.oauth.start_oauth(profile, redirect_uri, extra_scopes, Utc::now()).await
    }

    pub async fn complete_oauth(
        &self,
        profile: SecurityProfile,
        state: &str,
        code: &str,
        iss: Option<&str>,
    ) -> Result<OrbioConnectionStatus, OrbioError> {
        self.oauth.complete_oauth(profile, state, code, iss, Utc::now()).await
    }

    pub async fn refresh_key_info(&self, profile: SecurityProfile) -> Result<OrbioAccountKeyInfo, OrbioError> {
        self.oauth.refresh_key_info(profile, Utc::now()).await
    }

    pub async fn disconnect_local(&self) -> Result<(), OrbioError> {
        self.oauth.disconnect_local().await
    }

    pub async fn revoke_upstream(&self, profile: SecurityProfile) -> Result<bool, OrbioError> {
        self.oauth.revoke_upstream(profile).await
    }

    pub fn cancel_operation(&self, operation_id: Uuid) {
        if let Ok(mut set) = self.cancelled_ops.lock() {
            set.insert(operation_id);
        }
    }

    /// Fetches Orbio's live attested Incognito model list (`GET /api/v1/incognito/models`).
    pub async fn list_private_models(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OrbioPrivateModel>, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Incognito")));
        }
        let token = self.oauth.access_token(profile, Utc::now()).await.ok();
        let req = WorkerHttpRequest {
            method: "GET".into(),
            url: format!("{}/incognito/models", self.api_v1_base.trim_end_matches('/')),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        let resp = self
            .broker
            .execute_worker_request(profile, &req, token.as_deref().map(String::as_str), via_tor)
            .await?;
        let bytes = BASE64.decode(&resp.body_base64).unwrap_or_default();
        if !(200..300).contains(&resp.status) {
            return Err(OrbioError::UpstreamError {
                status: resp.status,
                code: "incognito_models_failed".into(),
                message: String::from_utf8_lossy(&bytes).into_owned(),
                retryable: resp.status >= 500,
            });
        }
        parse_incognito_models(&bytes)
    }

    /// Fetches Orbio's live 737-model Standard Gateway list (`GET /api/v1/models`).
    pub async fn list_gateway_models(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OrbioGatewayModel>, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Gateway")));
        }
        let token = self.oauth.access_token(profile, Utc::now()).await.ok();
        let req = WorkerHttpRequest {
            method: "GET".into(),
            url: format!("{}/models", self.api_v1_base.trim_end_matches('/')),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        let resp = self
            .broker
            .execute_worker_request(profile, &req, token.as_deref().map(String::as_str), via_tor)
            .await?;
        let bytes = BASE64.decode(&resp.body_base64).unwrap_or_default();
        if !(200..300).contains(&resp.status) {
            return Err(OrbioError::UpstreamError {
                status: resp.status,
                code: "gateway_models_failed".into(),
                message: String::from_utf8_lossy(&bytes).into_owned(),
                retryable: resp.status >= 500,
            });
        }
        parse_gateway_models(&bytes)
    }

    /// Runs attested readiness check (`doctor`) against a serving provider + model inside the
    /// zero-network sandboxed Incognito worker.
    pub async fn doctor(
        &self,
        profile: SecurityProfile,
        provider: OrbioServingProvider,
        model: &str,
        via_tor: bool,
    ) -> Result<Value, OrbioError> {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Incognito")));
        }
        let token = self.oauth.access_token(profile, Utc::now()).await?;
        let (node_bin, worker_script) = self.resolved_worker_paths();
        let (Some(node_bin), Some(worker_script)) = (node_bin, worker_script) else {
            return Err(OrbioError::WorkerUnavailable(
                "Pinned Node runtime (>=22.15) or workers/orbio-incognito/src/worker.mjs not found.".into(),
            ));
        };
        let mut worker = SandboxedOrbioWorker::spawn(
            &node_bin,
            &worker_script,
            self.data_dir.join("orbio-worker-stderr.log"),
        )?;
        worker
            .call(
                profile,
                "doctor",
                json!({
                    "baseUrl": self.api_v1_base,
                    "provider": provider.as_str(),
                    "model": model,
                    "sentinelToken": ORBIO_BROKER_SENTINEL_TOKEN,
                }),
                &self.broker,
                Some(token.as_str()),
                via_tor,
                |_| {},
            )
            .await
    }

    /// Executes a verified Orbio Incognito private-text request:
    /// - Enforces `SecurityProfile::PrivateCloud`
    /// - Reserves against `SpendLedger` + persists pre-dispatch `OperationJournal`
    /// - Launches zero-network `SandboxedOrbioWorker` bridged via `OrbioNetworkBroker`
    /// - Transitions `OperationJournal` to `Accepted` upon `'enclave'` stage (point of no return)
    /// - Verifies provider trust scope + cryptographic receipt before releasing plaintext
    /// - On any failure after `'enclave'`, records `OutcomeUnknown` + `CostPending` + `"Answer unavailable. Charge status pending."`
    /// - NEVER silently falls back to `OrbioGateway`.
    pub async fn run_private_text<F>(
        &self,
        profile: SecurityProfile,
        req: &OrbioPrivateTextRequest,
        spend_policy: &SpendPolicy,
        spend_ledger: &mut SpendLedger,
        mut on_stage: F,
    ) -> Result<OrbioPrivateTextResult, OrbioError>
    where
        F: FnMut(OrbioProgressStage),
    {
        if profile != SecurityProfile::PrivateCloud {
            return Err(OrbioError::ProfileBlocked(profile.refusal_message("Orbio Incognito")));
        }
        if req.prompt.trim().is_empty() {
            return Err(OrbioError::CapabilityUnsupported("empty prompt text".into()));
        }
        if req.model.trim().is_empty() {
            return Err(OrbioError::CapabilityUnsupported("empty model identifier".into()));
        }

        let (node_bin, worker_script) = self.resolved_worker_paths();
        let (Some(node_bin), Some(worker_script)) = (node_bin, worker_script) else {
            return Err(OrbioError::WorkerUnavailable(
                "Orbio Incognito runtime pack is not installed yet.".into(),
            ));
        };

        let now = Utc::now();
        let token = self.oauth.access_token(profile, now).await?;
        let prompt_hash = hex::encode(sha256(req.prompt.as_bytes()));
        let est_micro = req.estimated_cost_micro_usd.unwrap_or(100_000);
        let idem_key = format!("orbio-incognito-{}", Uuid::new_v4());

        let quote = SpendQuote {
            idempotency_key: idem_key,
            app_id: match req.caller {
                crate::task_grant::GrantCaller::App(id) => Some(id),
                crate::task_grant::GrantCaller::NativeChat => None,
            },
            service: format!("orbio.incognito.{}", req.provider.as_str()),
            provider: "orbio_incognito".into(),
            recipient: None,
            network: None,
            expected_chain_id: None,
            asset: "Orbio USD".into(),
            max_micro_usd: est_micro,
            leaves_this_device: format!(
                "Encrypted prompt to {} ({}) via Orbio Incognito.",
                req.provider.display_name(),
                req.model
            ),
            funding_kind: SpendFundingKind::AccountCredit,
        };
        let reservation_id = match spend_ledger.authorize(&quote, spend_policy, None, None, None, now) {
            SpendDecision::Approved { reservation_id } => reservation_id,
            SpendDecision::IdempotentReplay { .. } => {
                return Err(OrbioError::BudgetRejected("Duplicate request already settled.".into()));
            }
            SpendDecision::Rejected(rej) => return Err(OrbioError::BudgetRejected(rej.to_string())),
        };

        let op_rec = self
            .journal
            .lock()
            .map_err(|_| OrbioError::WorkerUnavailable("journal lock poisoned".into()))?
            .begin(req.grant_id, ProviderId::OrbioIncognito, Some(reservation_id), prompt_hash, now)
            .map_err(|e| OrbioError::WorkerUnavailable(format!("journal begin failed: {e}")))?;
        let op_id = op_rec.operation_id;

        let mut worker = match SandboxedOrbioWorker::spawn(
            &node_bin,
            &worker_script,
            self.data_dir.join("orbio-worker-stderr.log"),
        ) {
            Ok(w) => w,
            Err(e) => {
                spend_ledger.release(reservation_id, true);
                if let Ok(mut j) = self.journal.lock() {
                    let _ = j.transition(op_id, OperationState::Cancelled, None, Utc::now());
                }
                return Err(e);
            }
        };

        let mut reached_enclave = false;
        let call_res = worker
            .call(
                profile,
                "private_text",
                json!({
                    "baseUrl": self.api_v1_base,
                    "provider": req.provider.as_str(),
                    "model": req.model,
                    "prompt": req.prompt,
                    "maxTokens": req.max_tokens,
                    "sentinelToken": ORBIO_BROKER_SENTINEL_TOKEN,
                }),
                &self.broker,
                Some(token.as_str()),
                req.via_tor,
                |stage| {
                    if matches!(stage, OrbioProgressStage::Enclave | OrbioProgressStage::Verifying) {
                        reached_enclave = true;
                        if let Ok(mut j) = self.journal.lock() {
                            let _ = j.transition(
                                op_id,
                                OperationState::Accepted,
                                Some(CostStatus::CostPending),
                                Utc::now(),
                            );
                        }
                    }
                    on_stage(stage);
                },
            )
            .await;

        let was_cancelled = self
            .cancelled_ops
            .lock()
            .map(|mut s| s.remove(&op_id))
            .unwrap_or(false);

        let raw = match call_res {
            Ok(val) if !was_cancelled => val,
            Ok(_) => {
                on_stage(OrbioProgressStage::OutcomeUnknown);
                return Err(self.handle_post_or_pre_failure(
                    op_id,
                    reservation_id,
                    reached_enclave,
                    req.provider,
                    &req.model,
                    "Cancelled by user.",
                    spend_ledger,
                ));
            }
            Err(err) => {
                if reached_enclave {
                    on_stage(OrbioProgressStage::OutcomeUnknown);
                    return Err(self.handle_post_or_pre_failure(
                        op_id,
                        reservation_id,
                        true,
                        req.provider,
                        &req.model,
                        &err.to_string(),
                        spend_ledger,
                    ));
                }
                spend_ledger.release(reservation_id, true);
                if let Ok(mut j) = self.journal.lock() {
                    let _ = j.transition(op_id, OperationState::Cancelled, None, Utc::now());
                }
                return Err(err);
            }
        };

        // Cryptographic evidence & scope verification BEFORE releasing answer text.
        let receipt = match policy::verify_worker_evidence_payload(op_id, req.provider, &req.model, &raw) {
            Ok(r) => r,
            Err(verr) => {
                on_stage(OrbioProgressStage::OutcomeUnknown);
                return Err(self.handle_post_or_pre_failure(
                    op_id,
                    reservation_id,
                    true,
                    req.provider,
                    &req.model,
                    &verr.to_string(),
                    spend_ledger,
                ));
            }
        };

        let text = raw
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                self.handle_post_or_pre_failure(
                    op_id,
                    reservation_id,
                    true,
                    req.provider,
                    &req.model,
                    "Verified payload missing answer text.",
                    spend_ledger,
                )
            })?
            .to_string();
        let reasoning = raw.get("reasoning").and_then(Value::as_str).map(str::to_string);

        if let Ok(mut j) = self.journal.lock() {
            let _ = j.transition(op_id, OperationState::Completed, Some(CostStatus::Estimated), Utc::now());
        }
        spend_ledger.settle(reservation_id, est_micro, None, receipt.receipt_id.clone());
        self.record_receipt(receipt.clone());
        on_stage(OrbioProgressStage::Verified);

        Ok(OrbioPrivateTextResult {
            operation_id: op_id,
            provider: req.provider,
            model: req.model.clone(),
            text,
            reasoning,
            receipt,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_post_or_pre_failure(
        &self,
        op_id: Uuid,
        reservation_id: Uuid,
        reached_enclave: bool,
        provider: OrbioServingProvider,
        model: &str,
        detail: &str,
        spend_ledger: &mut SpendLedger,
    ) -> OrbioError {
        if reached_enclave {
            if let Ok(mut j) = self.journal.lock() {
                let _ = j.transition(
                    op_id,
                    OperationState::OutcomeUnknown,
                    Some(CostStatus::CostPending),
                    Utc::now(),
                );
            }
            spend_ledger.mark_ambiguous(reservation_id);
            self.record_receipt(OrbioVerificationReceipt {
                operation_id: op_id,
                receipt_id: None,
                serving_provider: provider,
                model: model.to_string(),
                protocol: provider.protocol_label().to_string(),
                outcome: OrbioVerificationOutcome::UnverifiedOutcomeUnknown,
                scope: policy::trust_scope_for(provider),
                attestation_checks: Vec::new(),
                receipt_checks: Vec::new(),
                prompt_tokens: None,
                completion_tokens: None,
                cost_status: CostStatus::CostPending,
                charge_notice: Some(AMBIGUOUS_CHARGE_NOTICE.to_string()),
                recorded_at: Utc::now(),
            });
            OrbioError::ChargeStatusPending {
                notice: AMBIGUOUS_CHARGE_NOTICE.to_string(),
                detail: detail.to_string(),
                operation_id: op_id,
            }
        } else {
            spend_ledger.release(reservation_id, true);
            if let Ok(mut j) = self.journal.lock() {
                let _ = j.transition(op_id, OperationState::Cancelled, None, Utc::now());
            }
            OrbioError::VerificationFailed(detail.to_string())
        }
    }

    pub async fn list_tools(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OrbioToolSpec>, OrbioError> {
        tools::list_tools(profile, &self.oauth, &self.broker, Some(&self.api_v1_base), via_tor).await
    }

    pub async fn call_tool(
        &self,
        profile: SecurityProfile,
        req: &OrbioToolCallRequest,
        spend_policy: &SpendPolicy,
        spend_ledger: &mut SpendLedger,
    ) -> Result<OrbioToolCallResult, OrbioError> {
        tools::call_tool(
            profile,
            &self.oauth,
            &self.broker,
            Some(&self.api_v1_base),
            req,
            spend_policy,
            spend_ledger,
        )
        .await
    }

    pub async fn list_infra_tools(
        &self,
        profile: SecurityProfile,
        via_tor: bool,
    ) -> Result<Vec<OrbioInfraToolSpec>, OrbioError> {
        infra::list_infra_tools(profile, &self.oauth, &self.broker, Some(&self.api_v1_base), via_tor).await
    }

    pub async fn call_infra_tool(
        &self,
        profile: SecurityProfile,
        req: &OrbioInfraCallRequest,
        spend_policy: &SpendPolicy,
        spend_ledger: &mut SpendLedger,
    ) -> Result<OrbioInfraCallResult, OrbioError> {
        infra::call_infra_tool(
            profile,
            &self.oauth,
            &self.broker,
            Some(&self.api_v1_base),
            req,
            &self.journal,
            spend_policy,
            spend_ledger,
        )
        .await
    }
}

pub fn parse_incognito_models(body: &[u8]) -> Result<Vec<OrbioPrivateModel>, OrbioError> {
    let v: Value = serde_json::from_slice(body).map_err(|e| OrbioError::UpstreamError {
        status: 502,
        code: "incognito_models_parse".into(),
        message: e.to_string(),
        retryable: false,
    })?;
    let items = v
        .get("data")
        .or_else(|| v.get("models"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else { continue };
        let provider = item
            .get("provider")
            .or_else(|| item.get("confidential_provider"))
            .and_then(Value::as_str)
            .and_then(OrbioServingProvider::parse)
            .unwrap_or(OrbioServingProvider::Phala);
        let pricing = item.get("pricing").and_then(Value::as_object);
        let rate = |k: &str| {
            pricing
                .and_then(|p| p.get(k))
                .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .filter(|x| x.is_finite())
        };
        out.push(OrbioPrivateModel {
            provider,
            id: id.to_string(),
            name: item.get("name").and_then(Value::as_str).unwrap_or(id).to_string(),
            context_length: item.get("context_length").or_else(|| item.get("contextWindow")).and_then(Value::as_u64),
            max_output_tokens: item.get("max_output_tokens").or_else(|| item.get("maxOutput")).and_then(Value::as_u64),
            input_usd_per_mtok: rate("prompt").or_else(|| rate("input")),
            output_usd_per_mtok: rate("completion").or_else(|| rate("output")),
        });
    }
    Ok(out)
}

pub fn parse_gateway_models(body: &[u8]) -> Result<Vec<OrbioGatewayModel>, OrbioError> {
    let v: Value = serde_json::from_slice(body).map_err(|e| OrbioError::UpstreamError {
        status: 502,
        code: "gateway_models_parse".into(),
        message: e.to_string(),
        retryable: false,
    })?;
    let items = v
        .get("data")
        .or_else(|| v.get("models"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else { continue };
        let pricing = item.get("pricing").and_then(Value::as_object);
        let rate = |k: &str| {
            pricing
                .and_then(|p| p.get(k))
                .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                .filter(|x| x.is_finite())
        };
        let modalities: Vec<String> = item
            .get("architecture")
            .and_then(|a| a.get("input_modalities"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        out.push(OrbioGatewayModel {
            id: id.to_string(),
            name: item.get("name").and_then(Value::as_str).unwrap_or(id).to_string(),
            context_length: item.get("context_length").and_then(Value::as_u64),
            supports_tools: item
                .get("supported_parameters")
                .and_then(Value::as_array)
                .is_none_or(|p| p.iter().any(|v| v.as_str() == Some("tools"))),
            supports_vision: modalities.iter().any(|m| m.eq_ignore_ascii_case("image")),
            input_usd_per_mtok: rate("prompt").or_else(|| rate("input")),
            output_usd_per_mtok: rate("completion").or_else(|| rate("output")),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::State, http::HeaderMap, routing::{get, post}};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn policy_enforces_incognito_capability_gate_and_distinct_provider_scopes() {
        // Streaming, tools, multi-role, and vision MUST fail closed before dispatch.
        assert!(matches!(
            policy::validate_incognito_openai_compat_request(&json!({"stream": true, "messages": [{"role": "user", "content": "hi"}]})),
            Err(OrbioError::CapabilityUnsupported(_))
        ));
        assert!(matches!(
            policy::validate_incognito_openai_compat_request(&json!({"tools": [{"type": "function"}], "messages": [{"role": "user", "content": "hi"}]})),
            Err(OrbioError::CapabilityUnsupported(_))
        ));
        assert!(matches!(
            policy::validate_incognito_openai_compat_request(&json!({"messages": [{"role": "system", "content": "sys"}, {"role": "user", "content": "hi"}]})),
            Err(OrbioError::CapabilityUnsupported(_))
        ));
        assert!(matches!(
            policy::validate_incognito_openai_compat_request(&json!({"messages": [{"role": "user", "content": [{"type": "image_url"}]}]})),
            Err(OrbioError::CapabilityUnsupported(_))
        ));
        let (prompt, max_tok) = policy::validate_incognito_openai_compat_request(
            &json!({"messages": [{"role": "user", "content": "Explain TDX"}], "max_tokens": 512}),
        )
        .unwrap();
        assert_eq!((prompt.as_str(), max_tok), ("Explain TDX", Some(512)));

        // Provider trust scopes are distinct and strictly preserve keyCustodyAppraised = false.
        let phala = policy::trust_scope_for(OrbioServingProvider::Phala);
        let near = policy::trust_scope_for(OrbioServingProvider::Near);
        let orbio = policy::trust_scope_for(OrbioServingProvider::OrbioPrivate);
        assert_eq!(phala.upstream_evidence, "attested-gateway-assertion");
        assert_eq!(near.upstream_evidence, "model-enclave-signature");
        assert!(orbio.compose_pinned && !near.compose_pinned);
        assert!(!phala.key_custody_appraised && !near.key_custody_appraised && !orbio.key_custody_appraised);

        // Tampered or mismatched evidence fails closed.
        let bad = json!({"evidence": {"provider": "phala", "attestationChecks": ["ok"]}});
        assert!(matches!(
            policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Near, "m", &bad),
            Err(OrbioError::VerificationFailed(_))
        ));
        let empty = json!({"evidence": {"provider": "near", "attestationChecks": []}});
        assert!(matches!(
            policy::verify_worker_evidence_payload(Uuid::new_v4(), OrbioServingProvider::Near, "m", &empty),
            Err(OrbioError::VerificationFailed(_))
        ));
    }

    #[tokio::test]
    async fn broker_partitions_bearer_strictly_to_orbio_api_and_strips_on_collateral() {
        let seen_api_auth = Arc::new(Mutex::new(Option::<String>::None));
        let seen_col_auth = Arc::new(Mutex::new(Option::<String>::None));

        let api_auth_ref = seen_api_auth.clone();
        let api_app = Router::new().route(
            "/api/v1/incognito/models",
            get(move |headers: HeaderMap| {
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string);
                *api_auth_ref.lock().unwrap() = auth;
                async { r#"{"data":[{"id":"deepseek/deepseek-v3.2","provider":"phala"}]}"# }
            }),
        );
        let col_auth_ref = seen_col_auth.clone();
        let col_app = Router::new().route(
            "/sgx/certification/v4/tcb",
            get(move |headers: HeaderMap| {
                let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string);
                *col_auth_ref.lock().unwrap() = auth;
                async { "{}" }
            }),
        );

        let api_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_addr = api_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(api_listener, api_app).await.unwrap(); });

        let col_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let col_addr = col_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(col_listener, col_app).await.unwrap(); });

        let broker = OrbioNetworkBroker::with_test_origins(
            Some(format!("http://{api_addr}")),
            Some(format!("http://{col_addr}")),
        );

        // LocalOnly and AnonCloud MUST block every broker call.
        let req_api = WorkerHttpRequest {
            method: "GET".into(),
            url: format!("http://{api_addr}/api/v1/incognito/models"),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        assert!(matches!(
            broker.execute_worker_request(SecurityProfile::LocalOnly, &req_api, Some("tok-123"), false).await,
            Err(OrbioError::ProfileBlocked(_))
        ));
        assert!(matches!(
            broker.execute_worker_request(SecurityProfile::AnonCloud, &req_api, Some("tok-123"), false).await,
            Err(OrbioError::ProfileBlocked(_))
        ));

        // Tor requested without configured proxy MUST fail closed.
        assert!(matches!(
            broker.execute_worker_request(SecurityProfile::PrivateCloud, &req_api, Some("tok-123"), true).await,
            Err(OrbioError::TorNotQualified(_))
        ));

        // PrivateCloud injects Bearer on OrbioApi...
        let resp = broker
            .execute_worker_request(SecurityProfile::PrivateCloud, &req_api, Some("tok-123"), false)
            .await
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(seen_api_auth.lock().unwrap().as_deref(), Some("Bearer tok-123"));

        // ...and STRIPS Authorization even if the worker tried to pass one on AttestationCollateral!
        let mut hostile_headers = BTreeMap::new();
        hostile_headers.insert("authorization".into(), "Bearer leaked-attempt".into());
        let req_col = WorkerHttpRequest {
            method: "GET".into(),
            url: format!("http://{col_addr}/sgx/certification/v4/tcb"),
            headers: hostile_headers,
            body_base64: None,
        };
        let col_resp = broker
            .execute_worker_request(SecurityProfile::PrivateCloud, &req_col, Some("tok-123"), false)
            .await
            .unwrap();
        assert_eq!(col_resp.status, 200);
        assert_eq!(*seen_col_auth.lock().unwrap(), None, "Bearer MUST NEVER reach collateral hosts");

        // Unallowlisted external host MUST fail closed.
        let evil = WorkerHttpRequest {
            method: "GET".into(),
            url: "https://evil.example/steal".into(),
            headers: BTreeMap::new(),
            body_base64: None,
        };
        assert!(matches!(
            broker.execute_worker_request(SecurityProfile::PrivateCloud, &evil, Some("tok-123"), false).await,
            Err(OrbioError::BrokerBlocked(_))
        ));
    }

    #[tokio::test]
    async fn oauth_single_refresh_authority_prevents_replay_and_recovers_safely() {
        #[derive(Clone)]
        struct MockState {
            refresh_calls: Arc<AtomicUsize>,
            fail_next_refresh: Arc<Mutex<bool>>,
        }
        let st = MockState {
            refresh_calls: Arc::new(AtomicUsize::new(0)),
            fail_next_refresh: Arc::new(Mutex::new(false)),
        };

        let app = Router::new()
            .route(
                "/api/oauth/token",
                post(|State(s): State<MockState>, body: String| async move {
                    if body.contains("grant_type=authorization_code") {
                        return (
                            axum::http::StatusCode::OK,
                            axum::Json(json!({
                                "access_token": "acc_v1",
                                "refresh_token": "ref_v1",
                                "expires_in": 60,
                                "scope": "balance inference tools infra"
                            })),
                        );
                    }
                    let n = s.refresh_calls.fetch_add(1, Ordering::SeqCst) + 1;
                    if *s.fail_next_refresh.lock().unwrap() {
                        return (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            axum::Json(json!({"error": "server_error"})),
                        );
                    }
                    (
                        axum::http::StatusCode::OK,
                        axum::Json(json!({
                            "access_token": format!("acc_v{}", n + 1),
                            "refresh_token": format!("ref_v{}", n + 1),
                            "expires_in": 3600,
                            "scope": "balance inference tools infra"
                        })),
                    )
                }),
            )
            .route(
                "/api/v1/key",
                get(|| async {
                    axum::Json(json!({
                        "balance_usd": 14.50,
                        "usage_usd": 1.25,
                        "app": { "fee_bps": 50 },
                        "scopes": ["balance", "inference", "tools", "infra"]
                    }))
                }),
            )
            .route("/api/oauth/revoke", post(|| async { axum::http::StatusCode::OK }))
            .with_state(st.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let dir = tempfile::tempdir().unwrap();
        let base = format!("http://{addr}");
        let oauth = Arc::new(OrbioOAuthManager::with_endpoints(
            dir.path().to_path_buf(),
            base.clone(),
            format!("{base}/api/v1"),
        ));
        let now = Utc::now();

        // Restricted profile blocks start_oauth.
        assert!(matches!(
            oauth.start_oauth(SecurityProfile::LocalOnly, super::super::ORBIO_MAC_REDIRECT_URI, &[], now).await,
            Err(OrbioError::ProfileBlocked(_))
        ));
        // Unregistered redirect URI rejected.
        assert!(matches!(
            oauth.start_oauth(SecurityProfile::PrivateCloud, "https://evil.example/cb", &[], now).await,
            Err(OrbioError::OAuthFailed(_))
        ));

        let pending = oauth
            .start_oauth(SecurityProfile::PrivateCloud, super::super::ORBIO_MAC_REDIRECT_URI, &[], now)
            .await
            .unwrap();
        // Wrong iss rejected.
        assert!(matches!(
            oauth.complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", Some("https://evil.orbio.so"), now).await,
            Err(OrbioError::OAuthFailed(_))
        ));

        let status = oauth
            .complete_oauth(SecurityProfile::PrivateCloud, &pending.state, "code1", Some(&base), now)
            .await
            .unwrap();
        assert_eq!(status.state, super::super::OrbioConnectionState::Connected);
        assert_eq!(status.key_info.as_ref().and_then(|k| k.app_fee_bps), Some(50));

        // Two concurrent callers requesting expired token MUST serialize to exactly ONE refresh call!
        let later = now + chrono::Duration::seconds(120);
        let (o1, o2) = (oauth.clone(), oauth.clone());
        let (t1, t2) = tokio::join!(
            o1.access_token(SecurityProfile::PrivateCloud, later),
            o2.access_token(SecurityProfile::PrivateCloud, later),
        );
        assert_eq!(t1.unwrap().as_str(), "acc_v2");
        assert_eq!(t2.unwrap().as_str(), "acc_v2");
        assert_eq!(st.refresh_calls.load(Ordering::SeqCst), 1, "concurrent refresh must execute exactly once");

        // Failed/uncertain refresh transitions to RefreshUncertain and blocks subsequent replays!
        *st.fail_next_refresh.lock().unwrap() = true;
        let much_later = later + chrono::Duration::seconds(4000);
        assert!(matches!(
            oauth.access_token(SecurityProfile::PrivateCloud, much_later).await,
            Err(OrbioError::RefreshUncertain(_))
        ));
        let calls_after_fail = st.refresh_calls.load(Ordering::SeqCst);
        // Subsequent call MUST NOT hit /api/oauth/token again while RefreshUncertain!
        assert!(matches!(
            oauth.access_token(SecurityProfile::PrivateCloud, much_later).await,
            Err(OrbioError::RefreshUncertain(_))
        ));
        assert_eq!(st.refresh_calls.load(Ordering::SeqCst), calls_after_fail);

        // Offline local disconnect works even under LocalOnly.
        oauth.disconnect_local().await.unwrap();
        assert_eq!(oauth.status(SecurityProfile::LocalOnly).state, super::super::OrbioConnectionState::Disconnected);
    }

    #[tokio::test]
    async fn tools_and_infra_enforce_scopes_and_explicit_consent() {
        let dir = tempfile::tempdir().unwrap();
        let oauth = OrbioOAuthManager::new(dir.path().to_path_buf());
        let broker = OrbioNetworkBroker::new(None);
        let mut ledger = SpendLedger::in_memory();
        let journal = Mutex::new(OperationJournal::in_memory());
        let policy = SpendPolicy::enabled_defaults();

        // Missing tools/social scope fails closed.
        let pub_req = OrbioToolCallRequest {
            tool_name: "social.post".into(),
            arguments: json!({"text": "hello"}),
            publish_confirmed: false,
            max_cost_micro_usd: Some(10_000),
            idempotency_key: None,
            via_tor: false,
        };
        assert!(matches!(
            tools::call_tool(SecurityProfile::PrivateCloud, &oauth, &broker, None, &pub_req, &policy, &mut ledger).await,
            Err(OrbioError::ScopeRequired(s)) if s == "social"
        ));

        // Missing infra scope fails closed.
        let infra_req = OrbioInfraCallRequest {
            tool_name: "workspace.create".into(),
            arguments: json!({"provider": "e2b"}),
            idempotency_key: None,
            max_cost_micro_usd: Some(100_000),
            expiry_deletion_accepted: false,
            non_abortable_accepted: false,
            via_tor: false,
        };
        assert!(matches!(
            infra::call_infra_tool(SecurityProfile::PrivateCloud, &oauth, &broker, None, &infra_req, &journal, &policy, &mut ledger).await,
            Err(OrbioError::ScopeRequired(s)) if s == "infra"
        ));
    }

    #[tokio::test]
    async fn sandboxed_incognito_worker_runs_under_zero_network_containment() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let worker_script = manifest_dir.join("../../../workers/orbio-incognito/src/worker.mjs");
        if !worker_script.is_file() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (node_opt, _) = locate_incognito_worker(dir.path());
        let Some(node_bin) = node_opt else { return; };

        let mut worker = SandboxedOrbioWorker::spawn(
            &node_bin,
            &worker_script,
            dir.path().join("orbio-sandbox-test.log"),
        )
        .expect("sandboxed worker should spawn cleanly under zero-network sandbox");
        let broker = OrbioNetworkBroker::new(None);
        let pong = worker
            .call(SecurityProfile::PrivateCloud, "ping", json!({}), &broker, None, false, |_| {})
            .await
            .expect("sandboxed worker ping must succeed");
        assert_eq!(pong["ok"], json!(true));
        assert_eq!(pong["fetchPatched"], json!(true));
        assert_eq!(pong["packageVersion"], json!("0.1.0-alpha.9"));
    }
}
