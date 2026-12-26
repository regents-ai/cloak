//! One engine session: holds the open wallet (or none yet) and serves one request at a time.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alloy::{
    eips::BlockId,
    network::TransactionBuilder,
    primitives::{Address, B256, U256},
    providers::Provider,
    rpc::types::TransactionRequest,
    signers::local::PrivateKeySigner,
    transports::http::reqwest::Url,
};
use kohaku_railgun::{
    caip::AssetId,
    crypto::keys::ByteKey,
    poi::types::PoiStatus,
    transact::{Spend, proved_transaction::{ProvedOperation, ProvedTx}},
};
use serde::de::DeserializeOwned;
use tokio::time::MissedTickBehavior;
use zeroize::Zeroizing;

use crate::{
    action::{self, Destination, Move, digits, hex_address, private_address},
    artifacts::{ArtifactServer, ArtifactStore},
    broadcast,
    chain::{self, Erc20, QuorumRpc, RailgunPool},
    chains, hardware,
    keys::{self, Keys},
    network::{Checkpoint, FeeOutput, Network, Railgun},
    phase2_views,
    phase3_swap_ai::{
        self, ExternalNotifyPayload, ExternalSwapExecutePayload, ExternalSwapQuoteRequest,
        HARD_MAX_FEE_RATIO_BPS, HARD_MAX_SLIPPAGE_BPS, QUOTE_LIFETIME_SECS,
        clamp_quote_expiry_unix, compute_ai_fund_quote_sha256, compute_pair_rate_e8,
        compute_swap_price_impact_bps, compute_swap_quote_sha256, format_units_decimal,
        normalize_ai_target, parse_decimal_to_units, random_id, verify_ai_fund_execute,
        verify_swap_execute, verify_swap_quote,
    },
    protocol::{
        Action, ActivityEntry, BroadcastMode, BroadcastOptions, BroadcasterSpec,
        ChainlinkOracleReference, Code, EphemeralVaultStatus, EphemeralVaultsResponse, Failure,
        Gas, Header, NewPhrase, Op, OpenRequest, Opened, OracleSanity, PoolStatsRequest,
        PoolStatsSnapshot, PrewarmRequest, PrivacyAuditReport, PrivateAIFundingExecuteRequest,
        PrivateAIFundingExecuteResponse, PrivateAIFundingQuote, PrivateAIFundingQuoteRequest,
        PrivateBalance, PrivateSwapExecuteRequest, PrivateSwapExecuteResponse, PrivateSwapQuote,
        PrivateSwapQuoteRequest, Progress, PublicBalance, Quote, QuoteRequest, Reply, SendRequest,
        Sent, Snapshot, Step, SweepEphemeralRequest, SweepEphemeralResponse,
    },
    real_rails,
    state::{EphemeralVaultRecord, LeanPcsSubmissionRecord, RecoveryRow, Saved, StateFile, Token},
};

/// How often long work repeats its last progress line so the app knows the engine is alive.
const HEARTBEAT: Duration = Duration::from_secs(2);
/// Address whose transactions skip the RAILGUN contract's proof check during `eth_estimateGas`.
const VERIFICATION_BYPASS: Address = Address::new([
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xde, 0xad,
]);
/// Neutral non-bypass sender used for pre-broadcast `eth_simulateV1` (never links the user's EOA).
const NEUTRAL_RELAYER: Address =
    Address::new([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
/// Test-chain faucet amounts: 10 ETH and 1,000 USDC.
const FAUCET_ETH: u128 = 10_000_000_000_000_000_000;
const FAUCET_USDC: u128 = 1_000_000_000;
const EPHEMERAL_MIN_GAS_WEI: u128 = 5_000_000_000_000_000;
const ETH_DUST_RESERVE: u128 = 3_000_000_000_000_000;
const L2_EPHEMERAL_MIN_GAS_WEI: u128 = 150_000_000_000_000;
const L2_ETH_DUST_RESERVE: u128 = 200_000_000_000_000;
const LEAN_PCS_MODE_ERR: &str =
    "Use lean_pcs_build_envelope for experimental EIP-8141/8288 frame transactions.";
const REFRESH_AFTER_SEND_ERR: &str =
    "It went through, but the wallet could not update. Sync to see your balance.";

/// Callback that writes one progress line to standard output.
pub type Report = Arc<dyn Fn(Progress) + Send + Sync>;

type ValidatedBroadcast = (
    Option<FeeOutput>,
    Option<BroadcasterSpec>,
    Option<crate::protocol::RelayAdapt7702Spec>,
);

#[derive(Default)]
pub struct Session {
    wallet: Option<Wallet>,
}

impl Session {
    /// Parses one JSON request line and runs it.
    pub async fn handle(&mut self, line: &str, report: &Report) -> Result<Reply, Failure> {
        use crate::{
            frames_account, lean_pcs, privacy_pools_live as pp_live,
            privacy_pools_phase2 as pp_p2, privacy_pools_tx as pp_tx, stealth, sync_cache,
            typed_intents,
        };
        if let Some(w) = self.wallet.as_mut()
            && let Some(pp) = w.pp_live.as_mut()
        {
            pp.evict_worker_if_idle();
        }
        let Header { op } = parse(line)?;
        macro_rules! parse_do {
            ($req:ty, |$r:ident| $expr:expr) => {{
                let $r: $req = parse(line)?;
                $expr
            }};
            (wallet $req:ty, |$w:ident, $r:ident| $expr:expr) => {{
                let $r: $req = parse(line)?;
                let $w = self.wallet()?;
                $expr
            }};
        }
        match op {
            Op::Phrase => phrase(),
            Op::ExportViewingKey => {
                let mut vk = self.wallet()?.keys.export_viewing_key()?;
                Ok(Reply::ViewingKey(crate::protocol::ExportedViewingKey {
                    viewing_key: std::mem::take(&mut *vk),
                }))
            }
            Op::Open => {
                let req = parse::<OpenRequest>(line)?;
                // Drop any prior Wallet only after request parsing succeeds so malformed opens do not
                // tear down an active session, while still releasing loopback artifact ports for rebind.
                self.wallet = None;
                let (wallet, opened) = Wallet::open(req).await?;
                self.wallet = Some(wallet);
                Ok(Reply::Opened(opened))
            }
            Op::Sync => self.wallet()?.sync(report).await.map(Reply::Snapshot),
            Op::Prewarm => parse_do!(wallet PrewarmRequest, |w, r| w.artifacts.prewarm(r.circuits.as_deref(), report).await.map(Reply::Artifacts)),
            Op::Quote => parse_do!(wallet QuoteRequest, |w, r| w.quote(&r.action, &r.broadcast).await.map(|q| Reply::Quote(Box::new(q)))),
            Op::Send => parse_do!(wallet SendRequest, |w, r| w.send(&r.quote, report).await.map(Reply::Sent)),
            Op::Faucet => self.wallet()?.faucet().await.map(Reply::Snapshot),
            Op::PoolStats => {
                let req: PoolStatsRequest = parse(line).unwrap_or_default();
                self.wallet()?.pool_stats(req.protocol.as_deref()).await.map(Reply::PoolStats)
            }
            Op::NotesAndUtxos => Ok(Reply::Notes(self.wallet()?.notes_and_utxos().await)),
            Op::ActivityHistory => {
                let w = self.wallet()?;
                Ok(Reply::Activity(phase2_views::build_activity_snapshot(
                    w.network.chain_id(),
                    unix_now() as i64,
                    &w.meta.activity_history,
                )))
            }
            Op::SupportedChains => Ok(Reply::SupportedChains(chains::supported_chains_response())),
            Op::PrivateSwapQuote => parse_do!(wallet PrivateSwapQuoteRequest, |w, r| w.private_swap_quote(&r).await.map(|q| Reply::PrivateSwapQuote(Box::new(q)))),
            Op::PrivateSwapExecute => parse_do!(wallet PrivateSwapExecuteRequest, |w, r| w.private_swap_execute(&r, report).await.map(Reply::PrivateSwapExecute)),
            Op::PrivateAiFundQuote => parse_do!(wallet PrivateAIFundingQuoteRequest, |w, r| w.private_ai_fund_quote(&r).await.map(|q| Reply::PrivateAIFundingQuote(Box::new(q)))),
            Op::PrivateAiFundExecute => parse_do!(wallet PrivateAIFundingExecuteRequest, |w, r| w.private_ai_fund_execute(&r, report).await.map(Reply::PrivateAIFundingExecute)),
            Op::EphemeralVaults => self.wallet()?.ephemeral_vaults().await.map(Reply::EphemeralVaults),
            Op::SweepEphemeral => parse_do!(wallet SweepEphemeralRequest, |w, r| w.sweep_ephemeral(r.address_index, report).await.map(Reply::SweepEphemeral)),
            Op::AllocateEphemeralRecipient => parse_do!(wallet crate::protocol::AllocateEphemeralRecipientRequest, |w, r| w.allocate_ephemeral_recipient(&r).map(Reply::AllocatedEphemeral)),
            Op::PrivacyAudit => self.wallet()?.privacy_audit().await.map(|r| Reply::PrivacyAudit(Box::new(r))),
            Op::HardwareDevices => parse_do!(hardware::HardwareDevicesRequest, |r| Ok(Reply::HardwareDevices(hardware::hardware_devices(&r)))),
            Op::HardwareDeriveWallet => parse_do!(hardware::HardwareDeriveWalletRequest, |r| hardware::hardware_derive_wallet(&r).map(Reply::HardwareDeriveWallet)),
            Op::PrivacyPoolsManifests => Ok(Reply::PrivacyPoolsManifests(pp_tx::manifests_reply())),
            Op::PrivacyPoolsRoutes => parse_do!(pp_tx::PrivacyPoolsRoutesRequest, |r| pp_tx::routes_reply(r.chain_id).map(Reply::PrivacyPoolsRoutes)),
            Op::PrivacyPoolsPhase2Plan => parse_do!(pp_p2::Phase2HandoffPlanRequest, |r| pp_p2::build_phase2_handoff_plan(&r).map(|p| Reply::PrivacyPoolsPhase2Plan(Box::new(p)))),
            Op::PrivacyPoolsState => parse_do!(wallet pp_live::PrivacyPoolsStateRequest, |w, r| {
                Ok(Reply::PrivacyPoolsLiveState(Box::new(w.privacy_pools_state(&r.transaction_ids))))
            }),
            Op::PrivacyPoolsPrewarm => parse_do!(wallet pp_live::PrivacyPoolsPrewarmRequest, |w, r| w.pp_live_mut()?.prewarm(r.circuits.as_deref(), report).await.map(|s| Reply::PrivacyPoolsLiveState(Box::new(s)))),
            Op::PrivacyPoolsSync => {
                let req = serde_json::from_str::<pp_live::PrivacyPoolsSyncRequest>(line).unwrap_or_default();
                self.wallet()?
                    .privacy_pools_sync(req.rescan_notes)
                    .await
                    .map(|s| Reply::PrivacyPoolsLiveState(Box::new(s)))
            }
            Op::PrivacyPoolsPrepare => parse_do!(wallet pp_live::PrivacyPoolsPrepareRequest, |w, r| {
                let (signer, rpc) = (w.sender()?, w.rpc.clone());
                w.pp_live_mut()?.prepare(&r, &signer, &rpc).await.map(|p| Reply::PrivacyPoolsPreparedPlan(Box::new(p)))
            }),
            Op::PrivacyPoolsExecute => parse_do!(wallet pp_live::PrivacyPoolsExecuteRequest, |w, r| w.privacy_pools_execute(&r, report).await.map(|res| Reply::PrivacyPoolsExecuted(Box::new(res)))),
            Op::PrivacyPoolsReconcile => parse_do!(wallet pp_live::PrivacyPoolsReconcileRequest, |w, r| {
                w.privacy_pools_reconcile(r.op_id.as_deref()).await.map(|s| Reply::PrivacyPoolsLiveState(Box::new(s)))
            }),
            Op::PqFramesCapabilities => parse_do!(frames_account::PqFramesCapabilitiesRequest, |r| Ok(Reply::PqFramesCapabilities(frames_account::capabilities_reply(r.chain_id)))),
            Op::PqFramesPlanPreview => parse_do!(frames_account::PqFramesPlanPreviewRequest, |r| frames_account::build_dev_plan_preview(&r).map(|p| Reply::PqFramesPlanPreview(Box::new(p)))),
            Op::LeanPcsStatus => parse_do!(lean_pcs::LeanPcsStatusRequest, |r| {
                let (keys, chain_id) = match self.wallet.as_ref() {
                    Some(w) => (Some(&w.keys), w.network.chain_id()),
                    None => (None, 31_337),
                };
                lean_pcs::handle_status_optional(keys, chain_id, &r).map(Reply::LeanPcsStatus)
            }),
            Op::LeanPcsProvePrototypeMembership => parse_do!(lean_pcs::LeanPcsProveRequest, |r| {
                let (chain_id, recovery_complete) = self
                    .wallet
                    .as_ref()
                    .map_or((31_337, true), |w| (w.network.chain_id(), w.meta.recovery_complete));
                lean_pcs::handle_prove_prototype(chain_id, recovery_complete, &r)
                    .map(Reply::LeanPcsProvePrototypeMembership)
            }),
            Op::LeanPcsProveWhirClaim => parse_do!(lean_pcs::LeanPcsWhirRequest, |r| {
                let (chain_id, recovery_complete) = self
                    .wallet
                    .as_ref()
                    .map_or((31_337, true), |w| (w.network.chain_id(), w.meta.recovery_complete));
                lean_pcs::handle_prove_whir(chain_id, recovery_complete, &r)
                    .map(Reply::LeanPcsProveWhirClaim)
            }),
            Op::LeanPcsBuildEnvelope => parse_do!(wallet lean_pcs::LeanPcsBuildEnvelopeRequest, |w, req| {
                let resp = lean_pcs::handle_build_envelope(&w.keys, w.network.chain_id(), w.meta.recovery_complete, &req).await?;
                w.meta.lean_pcs_submissions.push(LeanPcsSubmissionRecord {
                    profile_id: resp.profile_id.clone(),
                    spec_digest_hex: resp.spec_digest_hex.clone(),
                    deps_hash_hex: resp.deps_hash_hex.clone(),
                    canonical_signing_hash_hex: resp.canonical_signing_hash_hex.clone(),
                    lifecycle_stage: resp.lifecycle_stage.clone(),
                    receipt_id: resp.receipt_id.clone(),
                    created_at_unix: unix_now() as i64,
                });
                let _ = w.persist_metadata_if_saved();
                Ok(Reply::LeanPcsBuildEnvelope(resp))
            }),
            Op::LeanPcsBenchmark => {
                let w = self.wallet()?;
                lean_pcs::handle_benchmark(&w.keys, w.network.chain_id()).map(Reply::LeanPcsBenchmark)
            }
            Op::SyncCacheStatus => {
                let w = self.wallet()?;
                Ok(Reply::SyncCacheStatus(w.sync_cache.status(w.network.chain_id())))
            }
            Op::InstallSyncCache => parse_do!(wallet sync_cache::InstallSyncCacheRequest, |w, r| w.install_sync_cache(&r).await.map(Reply::SyncCacheStatus)),
            Op::StealthAddress => self.wallet()?.stealth_address().map(Reply::StealthAddress),
            Op::ResolveEns => parse_do!(wallet stealth::ResolveEnsRequest, |w, r| w.resolve_ens(&r).await.map(Reply::ResolvedEns)),
            Op::PrepareTypedIntent => parse_do!(wallet typed_intents::PrepareTypedIntentRequest, |w, r| w.prepare_typed_intent(&r).map(Reply::TypedIntentDryRun)),
            Op::Bn254Advisory => Ok(Reply::Bn254Advisory(typed_intents::bn254_advisory())),
            Op::ClearSignPreview => parse_do!(crate::clear_sign::ClearSignPreviewRequest, |r| {
                let rpc = self.wallet.as_ref().map(|w| &w.rpc);
                crate::clear_sign::preview_clear_sign_with_rpc(&r, rpc)
                    .await
                    .map(|res| Reply::ClearSignPreview(Box::new(res)))
            }),
            Op::AllowanceScan => {
                parse_do!(wallet crate::clear_sign::AllowanceScanRequest, |w, r| {
                    let owner = w.keys.public.as_ref().map(PrivateKeySigner::address);
                    crate::clear_sign::scan_allowances(w.network.chain_id(), owner, &w.rpc, &r)
                        .await
                        .map(Reply::AllowanceScan)
                })
            }
            Op::AllowanceRevokeBuild => {
                parse_do!(crate::clear_sign::AllowanceRevokeBuildRequest, |r| {
                    let from = self.wallet.as_ref().and_then(|w| w.keys.public.as_ref().map(PrivateKeySigner::address));
                    let rpc = self.wallet.as_ref().map(|w| &w.rpc);
                    crate::clear_sign::build_allowance_revoke(&r, from, rpc)
                        .await
                        .map(|res| Reply::AllowanceRevokeBuild(Box::new(res)))
                })
            }
            Op::AllowanceRevokeBroadcast | Op::Eip1559SignAndBroadcast => {
                let is_revoke = matches!(op, Op::AllowanceRevokeBroadcast);
                parse_do!(wallet crate::clear_sign::Eip1559SignAndBroadcastRequest, |w, r| {
                    let prefix = if is_revoke { "revoke" } else { "eip1559" };
                    let kind = if is_revoke { "allowance_revoke" } else { "clear_signed_tx" };
                    let binding_key = w.reserve_clear_sign_binding("eip1559", &r.binding)?;
                    let res = {
                        let signer = w.keys.public.as_ref();
                        if is_revoke {
                            crate::clear_sign::broadcast_allowance_revoke(w.network.chain_id(), &w.rpc, signer, &r).await
                        } else {
                            crate::clear_sign::sign_and_broadcast_eip1559(w.network.chain_id(), &w.rpc, signer, &r).await
                        }
                    };
                    let resp = w.record_clear_sign_outcome(
                        &binding_key,
                        prefix,
                        kind,
                        &r.binding,
                        r.binding.human_intent.max_network_fee_wei.clone(),
                        res,
                        |resp| (resp.status.clone(), resp.tx_hash.clone(), resp.action_summary.clone()),
                    )?;
                    Ok(Reply::Eip1559Broadcast(resp))
                })
            }
            Op::SafeTxPreview => parse_do!(crate::safe_vault::SafeTxPreviewRequest, |r| {
                crate::safe_vault::preview_safe_tx(&r)
                    .map(|res| Reply::SafeTxPreview(Box::new(res)))
            }),
            Op::SafeState => parse_do!(wallet crate::safe_vault::SafeStateRequest, |w, r| {
                crate::safe_vault::fetch_safe_state(w.network.chain_id(), &w.rpc, &r)
                    .await
                    .map(Reply::SafeState)
            }),
            Op::SafeTxExecute => parse_do!(wallet crate::safe_vault::SafeTxExecuteRequest, |w, r| {
                let signer = w.sender()?;
                let binding_key = w.reserve_clear_sign_binding("safe", &r.binding)?;
                let res = crate::safe_vault::execute_safe_tx(w.network.chain_id(), &w.rpc, &signer, &r).await;
                let resp = w.record_clear_sign_outcome(
                    &binding_key,
                    "safe",
                    "safe_exec",
                    &r.binding,
                    "0".to_owned(),
                    res,
                    |resp| (resp.status.clone(), resp.tx_hash.clone(), resp.action_summary.clone()),
                )?;
                Ok(Reply::SafeTxExecute(resp))
            }),
            Op::HardwareSignTx => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct HardwareSignTxRpcInput {
                    #[serde(flatten)]
                    req: hardware::HardwareSignTxRequest,
                    #[serde(default)]
                    device_id: Option<String>,
                    #[serde(default)]
                    execute_over_usb: bool,
                }
                parse_do!(HardwareSignTxRpcInput, |r| {
                    hardware::hardware_sign_tx_with_transport(
                        &r.req,
                        r.device_id.as_deref(),
                        r.execute_over_usb,
                    )
                    .map(Reply::HardwareSignTx)
                })
            }
            Op::PersonalSignMessage => {
                parse_do!(wallet hardware::PersonalSignMessageRequest, |w, r| {
                    let signer = w.sender()?;
                    hardware::sign_personal_message_local(&signer, &r)
                        .map(Reply::PersonalSignMessage)
                })
            }
            Op::HardwareSignMessage => parse_do!(hardware::HardwareSignMessageRequest, |r| {
                hardware::hardware_sign_message(&r).map(Reply::HardwareSignMessage)
            }),
            Op::DefiReadState => parse_do!(wallet crate::defi_modules::DefiReadStateRequest, |w, r| {
                let owner = w.keys.public.as_ref().map(PrivateKeySigner::address);
                crate::defi_modules::read_defi_state(w.network.chain_id(), owner, &w.rpc, &r)
                    .await
                    .map(Reply::DefiReadState)
            }),
            Op::DefiBuildPlan => parse_do!(crate::defi_modules::DefiBuildPlanRequest, |r| {
                let from = self.wallet.as_ref().and_then(|w| w.keys.public.as_ref().map(PrivateKeySigner::address));
                let rpc = self.wallet.as_ref().map(|w| &w.rpc);
                crate::defi_modules::build_defi_plan(&r, from, rpc)
                    .await
                    .map(|res| Reply::DefiBuildPlan(Box::new(res)))
            }),
        }
    }

    fn wallet(&mut self) -> Result<&mut Wallet, Failure> {
        self.wallet
            .as_mut()
            .ok_or_else(|| Failure::invalid_request("Open a wallet first.", "no wallet"))
    }
}

fn parse<T: DeserializeOwned>(line: &str) -> Result<T, Failure> {
    serde_json::from_str(line)
        .map_err(|_| Failure::invalid_request("That request could not be read.", "json"))
}

fn phrase() -> Result<Reply, Failure> {
    let mut phrase = keys::new_phrase().map_err(|_| Failure::internal("random"))?;
    Ok(Reply::Phrase(NewPhrase {
        phrase: std::mem::take(&mut *phrase),
    }))
}

/// Persisted wallet metadata bundled cleanly while preserving `Saved`'s exact wire schema.
#[derive(Default)]
struct WalletMeta {
    tokens: BTreeMap<Address, Token>,
    recovery_rows: BTreeMap<String, RecoveryRow>,
    activity_history: Vec<ActivityEntry>,
    next_ephemeral_index: u32,
    used_ephemeral_addresses: Vec<String>,
    consumed_quote_hashes: Vec<String>,
    ephemeral_vaults: Vec<EphemeralVaultRecord>,
    cached_pool_stats: Option<PoolStatsSnapshot>,
    lean_pcs_submissions: Vec<LeanPcsSubmissionRecord>,
    pq_key_reservations: BTreeMap<String, u64>,
    recovery_complete: bool,
    snapshot_stale: bool,
    stealth_start_block: Option<u64>,
}

macro_rules! wallet_meta_fields {
    ($cb:ident $(, $arg:expr)*) => {
        $cb!(
            $($arg,)*
            recovery_rows, activity_history, next_ephemeral_index, used_ephemeral_addresses,
            consumed_quote_hashes, ephemeral_vaults, cached_pool_stats, lean_pcs_submissions,
            pq_key_reservations, recovery_complete, snapshot_stale, stealth_start_block
        )
    };
}

impl WalletMeta {
    fn from_saved(saved: Option<Saved>) -> (Option<Checkpoint>, Option<Snapshot>, Self) {
        macro_rules! move_fields { ($s:expr, $($f:ident),+) => { Self { tokens: $s.tokens, $($f: $s.$f),+ } }; }
        match saved {
            Some(s) => (Some(s.checkpoint), (!s.snapshot_stale).then_some(s.snapshot), wallet_meta_fields!(move_fields, s)),
            None => (None, None, Self { recovery_complete: true, ..Self::default() }),
        }
    }

    fn to_saved(&self, checkpoint: Checkpoint, snapshot: Snapshot) -> Saved {
        macro_rules! clone_fields { ($s:expr, $cp:expr, $sn:expr, $($f:ident),+) => { Saved { checkpoint: $cp, snapshot: $sn, tokens: $s.tokens.clone(), $($f: $s.$f.clone()),+ } }; }
        wallet_meta_fields!(clone_fields, self, checkpoint, snapshot)
    }

    fn apply_metadata(&self, saved: &mut Saved) {
        macro_rules! copy_fields { ($s:expr, $dst:expr, $($f:ident),+) => { $($dst.$f = $s.$f.clone();)+ }; }
        wallet_meta_fields!(copy_fields, self, saved);
    }
}

struct Wallet {
    network: Network,
    rpc: QuorumRpc,
    keys: Keys,
    state: StateFile,
    artifacts: ArtifactStore,
    sync_cache: crate::sync_cache::SyncCacheV2Store,
    _artifact_server: ArtifactServer,
    railgun: Railgun,
    last_snapshot: Option<Snapshot>,
    meta: WalletMeta,
    /// Single unconsumed quote issued by `quote()` plus issuance unix timestamp (single-use & TTL-bound).
    pending_quote: Option<(Quote, u64)>,
    stuck_self_eoa: Option<StuckSelfEoa>,
    pending_swap_quotes: BTreeMap<String, PrivateSwapQuote>,
    pending_ai_fund_quotes: BTreeMap<String, PrivateAIFundingQuote>,
    pp_live: Option<crate::privacy_pools_live::PrivacyPoolsLiveSession>,
    poi_synced: bool,
}

#[derive(Clone)]
struct StuckSelfEoa { action: Action, nonce: u64, max_fee: u128, priority_fee: u128 }

struct GasFigures {
    limit: u64,
    max_fee: u128,
    priority_fee: u128,
}

impl Wallet {
    /// Uses no network.
    async fn open(request: OpenRequest) -> Result<(Self, Opened), Failure> {
        let OpenRequest {
            secret,
            network,
            state_directory,
            require_prewarmed_artifacts,
        } = request;
        let (network, rpc_urls) = Network::from_request(network)?;
        let keys = match &secret {
            crate::protocol::Secret::Phrase(p) => keys::from_phrase(p)
                .map_err(|_| Failure::new(Code::InvalidSecret, "That recovery phrase is not valid.", "phrase"))?,
            crate::protocol::Secret::ViewingKey(k) => keys::from_viewing_key(k)
                .map_err(|_| Failure::new(Code::InvalidSecret, "That viewing key is not valid.", "viewing key"))?,
        };
        drop(secret);
        if !state_directory.is_absolute() {
            return Err(Failure::invalid_request("The wallet folder must be a full path.", "state folder"));
        }
        crate::state::prepare_folder(&state_directory)?;
        let (legacy_name, instance_prefix) = network.state_file(&keys.wallet_id);
        let state = StateFile::new(
            &state_directory,
            &legacy_name,
            network.chain_id(),
            network.instance(),
            &keys.viewing,
        );
        if let Some(prefix) = instance_prefix {
            crate::state::remove_other_instances(&state_directory, &prefix, &legacy_name, state.path())?;
        }
        let (checkpoint, snapshot, mut meta) = WalletMeta::from_saved(state.load()?);
        if meta.stealth_start_block.is_none() {
            let initial = snapshot.as_ref().map_or(0, |s| s.block);
            meta.stealth_start_block = Some(crate::stealth::clamp_stealth_start_block(
                network.chain_id(),
                initial,
            ));
        }

        let artifacts = ArtifactStore::new(&state_directory, require_prewarmed_artifacts)?;
        let sync_cache = crate::sync_cache::SyncCacheV2Store::new(&state_directory)?;
        let artifact_status = artifacts.status();
        let (subsquid_ep, poi_ep) = if network.is_test() || !network.has_railgun_pool() {
            (None, None)
        } else {
            let cfg = network.config();
            (Some(cfg.subsquid_endpoint), Some(cfg.poi_endpoint))
        };
        let artifact_server = ArtifactServer::start_with_relay_and_sync_cache(
            artifacts.clone(),
            subsquid_ep,
            poi_ep,
            Some((sync_cache.clone(), network.chain_id())),
        )
        .await?;
        let rpc = QuorumRpc::new(&rpc_urls)?;
        let railgun = Railgun::open(
            &network,
            rpc.primary().clone(),
            checkpoint,
            keys.railgun.clone(),
            artifact_server.base_url(),
            artifact_server.subsquid_relay_url(),
            artifact_server.poi_relay_url(),
        )
        .await?;
        let opened = Opened {
            wallet_id: keys.wallet_id.clone(),
            private_address: keys.railgun.address().to_string(),
            public_address: keys.public.as_ref().map(|s| s.address().to_checksum(None)),
            can_send: keys.public.is_some(),
            snapshot: snapshot.clone(),
            artifacts: artifact_status,
            poi_posture: network.poi_posture().to_owned(),
            rpc_quorum_count: rpc.endpoint_count(),
            synced_block: railgun.synced_block(),
            pending_recovery_keys: meta.recovery_rows.keys().cloned().collect(),
            railgun_execution_allowed_on_chain: crate::real_rails::execution_allowed_on_chain(network.chain_id()),
            has_native_railgun_pool: network.has_railgun_pool(),
            recovery_complete: meta.recovery_complete,
        };
        let mut pp_secret = Zeroizing::new([0u8; 32]);
        pp_secret.copy_from_slice(&keys.viewing.as_bytes()[..32]);
        let mut pp_live = crate::privacy_pools_live::PrivacyPoolsLiveSession::open_if_supported(
            network.chain_id(),
            rpc_urls[0].to_string(),
            &state_directory,
            &pp_secret,
        )?;
        if let Some(pp) = pp_live.as_mut() {
            pp.spawn_idle_reaper();
        }
        let wallet = Self {
            network,
            rpc,
            keys,
            state,
            artifacts,
            sync_cache,
            _artifact_server: artifact_server,
            railgun,
            last_snapshot: snapshot,
            meta,
            pending_quote: None,
            stuck_self_eoa: None,
            pending_swap_quotes: BTreeMap::new(),
            pending_ai_fund_quotes: BTreeMap::new(),
            pp_live,
            poi_synced: false,
        };
        Ok((wallet, opened))
    }

    async fn sync(&mut self, report: &Report) -> Result<Snapshot, Failure> {
        self.rpc.check_chain(self.network.chain_id()).await?;
        self.refresh(report).await
    }

    fn ensure_railgun_pool(&self) -> Result<(), Failure> {
        Failure::reject_if(
            !self.network.has_railgun_pool(),
            "RAILGUN does not have a native pool on Base. Use the Privacy Pools tab on Base.",
            "railgun no_base_pool",
        )
    }

    async fn quote(&mut self, action: &Action, options: &BroadcastOptions) -> Result<Quote, Failure> {
        self.ensure_railgun_pool()?;
        let owner = self.sender()?.address();
        let chosen = Move::parse(action, self.network.chain_id())?;
        self.rpc.check_chain(self.network.chain_id()).await?;

        if matches!(chosen, Move::Deposit { .. }) && options.mode != BroadcastMode::SelfEoa {
            return Err(Failure::invalid_request(
                "Deposits must be submitted from the public wallet.",
                "broadcast mode",
            ));
        }
        let (fee_output, broadcaster_spec, relay7702_spec) =
            self.validate_broadcast_options(&chosen, options)?;
        let matched_retry = self.matching_retry_key(&chosen.action(), options.mode, options.retry_recovery_key.as_deref());
        if let Some(ref key) = matched_retry {
            self.ensure_retry_not_already_spent(key).await?;
        }
        crate::privacy_rail::ensure_recovery_complete(self.meta.recovery_complete)?;
        self.check_funds(&chosen, owner, fee_output.as_ref(), matched_retry.as_deref()).await?;

        let used = match &chosen {
            Move::Deposit { token, amount } => {
                let txs = self.deposit_transactions(*token, *amount, owner).await?;
                chain::simulate(self.rpc.primary(), txs).await?
            }
            Move::Spend { token, amount, to } => {
                let adapt = relay7702_spec.as_ref().map(|spec| {
                    let contract = hex_address(&spec.contract).expect("validated contract");
                    let tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                    let dummy_eoa = PrivateKeySigner::random().address();
                    (contract, broadcast::compute_7702_adapt_params(tip, 1, dummy_eoa))
                });
                let spends = self.spends(*token, *amount, to, fee_output.as_ref(), adapt).await?;
                let dummy = self.railgun.prove_dummy(&spends, &mut rand::rng()).await?;
                let (_, dummy_nfs) = extract_nullifiers(&dummy.proved_operations);
                ensure_no_inflight_nullifier_collision(&self.meta.recovery_rows, &dummy_nfs, matched_retry.as_deref())?;
                vec![chain::estimate_gas(self.rpc.primary(), dummy.tx_data.from(VERIFICATION_BYPASS)).await?]
            }
        };

        let (mut max_fee, mut priority_fee) = chain::fees(self.rpc.primary()).await?;
        if options.mode == BroadcastMode::SelfEoa
            && let Some((_, pm, pt)) = self.active_replacement_target(&chosen.action(), owner, matched_retry.as_deref()).await
        {
            priority_fee = priority_fee.max(chain::bump_replacement_fee(pt));
            max_fee = max_fee.max(chain::bump_replacement_fee(pm)).max(priority_fee);
        }
        let gas: Vec<GasFigures> = used
            .into_iter()
            .map(|u| GasFigures { limit: u + u / 5, max_fee, priority_fee })
            .collect();
        let network_fee = ceiling(&gas);

        let oracle_sanity = self
            .check_mode_fee_policy(
                options.mode,
                &chosen,
                owner,
                network_fee,
                broadcaster_spec.as_ref(),
                relay7702_spec.as_ref(),
                true,
            )
            .await?;

        let (protocol_fee, arrives) = self.protocol_fee_and_arrives(&chosen).await?;
        let quote = Quote {
            action: chosen.action(),
            protocol_fee: protocol_fee.to_string(),
            arrives: arrives.to_string(),
            network_fee: network_fee.to_string(),
            transactions: gas
                .iter()
                .map(|g| Gas {
                    gas_limit: g.limit.to_string(),
                    max_fee_per_gas: g.max_fee.to_string(),
                    max_priority_fee_per_gas: g.priority_fee.to_string(),
                })
                .collect(),
            broadcast_mode: options.mode,
            broadcaster: broadcaster_spec,
            relay_adapt_7702: relay7702_spec,
            oracle_sanity,
            retry_recovery_key: options.retry_recovery_key.clone(),
        };
        let now = unix_now();
        self.sweep_expired_pending_quote(now);
        self.pending_quote = Some((quote.clone(), now));
        Ok(quote)
    }

    fn sweep_expired_pending_quote(&mut self, now_unix: u64) {
        if self.pending_quote.as_ref().is_some_and(|(_, issued)| !quote_is_fresh(*issued, now_unix)) {
            self.pending_quote = None;
        }
    }

    fn sweep_expired_phase3_quotes(&mut self, now_unix: i64) {
        self.pending_swap_quotes.retain(|_, q| now_unix < q.expires_at_unix);
        self.pending_ai_fund_quotes.retain(|_, q| now_unix < q.expires_at_unix);
    }

    #[allow(clippy::too_many_arguments)]
    async fn prove_spend_guarded(
        &mut self,
        token: Address,
        amount: u128,
        to: &Destination,
        fee: Option<&FeeOutput>,
        adapt: Option<(Address, [u8; 32])>,
        collision_exclude: Option<Option<&str>>,
        required_shared: &[&[String]],
        report: &Report,
    ) -> Result<(ProvedTx, u32, Vec<String>), Failure> {
        report(Progress::Step { step: Step::Proving });
        let spends = self.spends(token, amount, to, fee, adapt).await?;
        let proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
        let (tree, nfs) = extract_nullifiers(&proved.proved_operations);
        let guard = collision_exclude
            .map_or(Ok(()), |ex| {
                ensure_no_inflight_nullifier_collision(&self.meta.recovery_rows, &nfs, ex)
            })
            .and_then(|()| {
                for prev in required_shared {
                    broadcast::require_shared_nullifier(prev, &nfs)?;
                }
                Ok(())
            });
        if let Err(err) = guard {
            self.railgun.discard(&proved.proved_operations).await;
            return Err(err);
        }
        Ok((proved, tree, nfs))
    }

    #[allow(clippy::too_many_arguments)]
    async fn confirm_and_finalize_relayed(
        &mut self,
        quote: &Quote,
        fee_str: &str,
        mode: BroadcastMode,
        tx_hash: B256,
        secondary_rpc_url: Option<&str>,
        recovery_key: String,
        used_url: String,
        failover_attempts: usize,
        ops: &[ProvedOperation],
        report: &Report,
    ) -> Result<Sent, Failure> {
        report(Progress::Step { step: Step::Confirming });
        let confirmed = self
            .confirm_or_abort(tx_hash, secondary_rpc_url, &recovery_key, ops)
            .await?;
        self.finalize_sent(
            quote,
            fee_str,
            vec![confirmed.to_string()],
            mode,
            Some(recovery_key),
            Some(used_url),
            failover_attempts,
        )
        .await
    }

    /// Recomputes everything from the quote's action and enforces single-use exact quote
    /// binding, live pool fee re-check, Chainlink oracle sanity (for broadcasters), and
    /// shared-nullifier mutual exclusion on alternate-broadcaster retries.
    async fn send(&mut self, quote: &Quote, report: &Report) -> Result<Sent, Failure> {
        self.ensure_railgun_pool()?;
        if !real_rails::execution_allowed_on_chain(self.network.chain_id()) {
            return Err(Failure::rejected(
                "Mainnet RAILGUN execution is compile-time locked pending independent cryptographic & protocol audit. Use Test Chain or Sepolia for testing, or Privacy Pools v2 Relayed Withdraw.",
                "railgun mainnet lock",
            ));
        }
        let signer = self.sender()?;
        let owner = signer.address();
        let chosen = Move::parse(&quote.action, self.network.chain_id())?;
        let gas = quote.transactions.iter().map(gas_figures).collect::<Result<Vec<_>, _>>()?;
        let terms = quoted_terms(quote)?;
        let options = BroadcastOptions {
            mode: quote.broadcast_mode,
            broadcaster: quote.broadcaster.clone(),
            relay_adapt_7702: quote.relay_adapt_7702.clone(),
            retry_recovery_key: quote.retry_recovery_key.clone(),
        };
        let (fee_output, broadcaster_spec, relay7702_spec) =
            self.validate_broadcast_options(&chosen, &options)?;

        let matched_retry = self.matching_retry_key(&quote.action, quote.broadcast_mode, quote.retry_recovery_key.as_deref());
        self.rpc.check_chain(self.network.chain_id()).await?;
        crate::privacy_rail::ensure_recovery_complete(self.meta.recovery_complete)?;
        self.check_funds(&chosen, owner, fee_output.as_ref(), matched_retry.as_deref()).await?;
        if terms != self.protocol_fee_and_arrives(&chosen).await? {
            return Err(out_of_date());
        }

        self.check_mode_fee_policy(
            quote.broadcast_mode,
            &chosen,
            owner,
            ceiling(&gas),
            broadcaster_spec.as_ref(),
            relay7702_spec.as_ref(),
            false,
        )
        .await?;

        let now_unix = unix_now();
        self.sweep_expired_pending_quote(now_unix);
        match &self.pending_quote {
            Some((q, issued)) if q == quote && quote_is_fresh(*issued, now_unix) => {}
            _ => {
                self.pending_quote = None;
                return Err(out_of_date());
            }
        }
        // Consume single-use quote before proving/submitting so replay can never double-broadcast.
        self.pending_quote = None;

        let retry_prev_nullifiers = match &matched_retry {
            Some(key) => Some(self.ensure_retry_not_already_spent(key).await?),
            None => None,
        };
        let retry_req: Vec<&[String]> = retry_prev_nullifiers.as_deref().into_iter().collect();

        match quote.broadcast_mode {
            BroadcastMode::SelfEoa => {
                let (transactions, operations, spend_nfs) = match &chosen {
                    Move::Deposit { token, amount } => {
                        let txs = self.deposit_transactions(*token, *amount, owner).await?;
                        if txs.len() != gas.len() {
                            return Err(out_of_date());
                        }
                        (txs, Vec::new(), None)
                    }
                    Move::Spend { token, amount, to } => {
                        if gas.len() != 1 {
                            return Err(out_of_date());
                        }
                        let (proved, tree, nfs) = self
                            .prove_spend_guarded(*token, *amount, to, None, None, Some(matched_retry.as_deref()), &retry_req, report)
                            .await?;
                        (vec![proved.tx_data], proved.proved_operations, Some((tree, nfs)))
                    }
                };
                let replace = self.active_replacement_target(&quote.action, owner, matched_retry.as_deref()).await;
                let price_res = self.price_self_eoa_txs(owner, transactions, &gas, replace).await;
                let (priced, final_max, final_tip) = self.discard_on_err(&operations, price_res).await?;
                let prior_row = matched_retry.as_deref().and_then(|k| self.meta.recovery_rows.get(k).cloned());
                let recovery_key = if let Some((tree, nfs)) = spend_nfs {
                    let rk = self
                        .commit_recovery_row(
                            &quote.action,
                            BroadcastMode::SelfEoa,
                            tree,
                            nfs,
                            None,
                            Some(final_max.to_string()),
                            None,
                            &operations,
                        )
                        .await?;
                    if let Some(row) = self.meta.recovery_rows.get_mut(&rk) {
                        row.nonce = replace.map(|(n, _, _)| n);
                        row.priority_fee = Some(final_tip);
                    }
                    Some(rk)
                } else {
                    None
                };
                if let Err(err) = chain::simulate(self.rpc.primary(), priced.clone()).await {
                    self.rollback_self_eoa_row(recovery_key.as_deref(), matched_retry.as_deref(), prior_row, &operations).await;
                    return Err(err);
                }
                report(Progress::Step { step: Step::Sending });
                let (start_nonce, pending) = match chain::broadcast_at_nonce(self.rpc.primary(), &signer, self.network.chain_id(), priced, replace.map(|(n, _, _)| n)).await {
                    Ok(res) => res,
                    Err(err) => {
                        if matches!(err.code, Code::Rejected) {
                            self.rollback_self_eoa_row(recovery_key.as_deref(), matched_retry.as_deref(), prior_row, &operations).await;
                        }
                        return Err(err);
                    }
                };
                if let Some(ref rk) = recovery_key
                    && let Some(row) = self.meta.recovery_rows.get_mut(rk)
                {
                    row.expected_tx_hash = pending.first().map(|p| format!("{:#x}", p.tx_hash()));
                    row.nonce = Some(start_nonce);
                    row.priority_fee = Some(final_tip);
                    let _ = self.persist_metadata_if_saved();
                }
                report(Progress::Step { step: Step::Confirming });
                let confirmed = match chain::confirm(pending).await {
                    Ok(hashes) => hashes,
                    Err(err) => {
                        if matches!(err.code, Code::Reverted) {
                            self.stuck_self_eoa = None;
                            if let Some(ref rk) = recovery_key {
                                self.abort_recovery_row(rk, &operations).await;
                            } else {
                                self.railgun.discard(&operations).await;
                            }
                        } else if matches!(err.code, Code::Network) {
                            self.stuck_self_eoa = Some(StuckSelfEoa { action: quote.action.clone(), nonce: start_nonce, max_fee: final_max, priority_fee: final_tip });
                        }
                        return Err(err);
                    }
                };
                self.stuck_self_eoa = None;
                if let Some(ref mk) = matched_retry {
                    self.meta.recovery_rows.remove(mk);
                }
                self.finalize_sent(quote, &quote.protocol_fee, confirmed.iter().map(ToString::to_string).collect(), BroadcastMode::SelfEoa, recovery_key, None, 0).await
            }

            BroadcastMode::PublicBroadcaster => {
                let spec = broadcaster_spec.as_ref().expect("validated broadcaster spec");
                let (token, amount, to) =
                    require_single_spend(&chosen, &gas, "Deposits cannot use a broadcaster.")?;
                let (mut proved, tree, primary_nullifiers) = self
                    .prove_spend_guarded(token, amount, to, fee_output.as_ref(), None, Some(matched_retry.as_deref()), &retry_req, report)
                    .await?;
                let recovery_key = self
                    .commit_recovery_row(
                        &quote.action,
                        BroadcastMode::PublicBroadcaster,
                        tree,
                        primary_nullifiers.clone(),
                        Some(spec.url.clone()),
                        Some(spec.max_fee_cap.clone()),
                        None,
                        &proved.proved_operations,
                    )
                    .await?;
                if let Err(err) = self.neutral_simulate(&proved.tx_data).await {
                    self.abort_recovery_row(&recovery_key, &proved.proved_operations).await;
                    return Err(err);
                }
                report(Progress::Step { step: Step::Sending });
                let mut used_url = spec.url.clone();
                let mut failover_attempts = 0usize;
                let mut attempt_res = self.submit_broadcaster(spec, &proved.tx_data, &primary_nullifiers).await;

                if let Err(ref primary_err) = attempt_res
                    && matches!(primary_err.code, Code::Network)
                    && !spec.fallback_broadcasters.is_empty()
                {
                    let fee_token = hex_address(&spec.fee_token).expect("validated fee token");
                    let fee_amount = digits::<u128>(&spec.fee_amount).expect("validated fee");
                    for fb in &spec.fallback_broadcasters {
                        failover_attempts += 1;
                        if self.any_nullifier_spent_hex(tree, &primary_nullifiers).await? {
                            self.abort_recovery_row(&recovery_key, &proved.proved_operations).await;
                            return Err(Failure::rejected("An earlier broadcast already confirmed on-chain. Sync to see your balance.", "failover nullifier spent"));
                        }
                        let fb_spec = BroadcasterSpec {
                            url: fb.url.clone(), railgun_address: fb.railgun_address.clone(),
                            fee_token: spec.fee_token.clone(), fee_amount: spec.fee_amount.clone(),
                            max_fee_cap: spec.max_fee_cap.clone(), fallback_broadcasters: Vec::new(),
                        };
                        let active_nfs = if fb.railgun_address == spec.railgun_address {
                            primary_nullifiers.clone()
                        } else {
                            self.railgun.discard(&proved.proved_operations).await;
                            let fb_fee = FeeOutput { to: private_address(&fb.railgun_address, self.network.chain_id())?, token: fee_token, amount: fee_amount };
                            let mut shared: Vec<&[String]> = vec![primary_nullifiers.as_slice()];
                            shared.extend(retry_req.iter().copied());
                            let (fb_proved, _, fb_nfs) = self
                                .prove_spend_guarded(token, amount, to, Some(&fb_fee), None, None, &shared, report)
                                .await?;
                            let sim_res = self.neutral_simulate(&fb_proved.tx_data).await;
                            self.discard_on_err(&fb_proved.proved_operations, sim_res).await?;
                            if let Some(existing) = self.meta.recovery_rows.get_mut(&recovery_key) {
                                for nf in &fb_nfs {
                                    if !existing.nullifiers.contains(nf) {
                                        existing.nullifiers.push(nf.clone());
                                    }
                                }
                                existing.broadcaster_url = Some(fb.url.clone());
                            }
                            if let Err(err) = self.persist_metadata_if_saved() {
                                self.railgun.discard(&fb_proved.proved_operations).await;
                                return Err(err);
                            }
                            proved = fb_proved;
                            fb_nfs
                        };
                        report(Progress::Step { step: Step::Sending });
                        match self.submit_broadcaster(&fb_spec, &proved.tx_data, &active_nfs).await {
                            Ok(hash) => {
                                used_url = fb.url.clone();
                                attempt_res = Ok(hash);
                                break;
                            }
                            Err(err) => attempt_res = Err(err),
                        }
                    }
                }

                let tx_hash = match attempt_res {
                    Ok(hash) => hash,
                    Err(err) => {
                        self.railgun.discard(&proved.proved_operations).await;
                        if matches!(err.code, Code::Rejected)
                            && failover_attempts == 0
                            && matched_retry.as_deref() != Some(recovery_key.as_str())
                        {
                            self.meta.recovery_rows.remove(&recovery_key);
                            let _ = self.persist_metadata_if_saved();
                        }
                        return Err(err);
                    }
                };
                if let Some(row) = self.meta.recovery_rows.get_mut(&recovery_key) {
                    row.expected_tx_hash = Some(format!("{tx_hash:#x}"));
                }
                let _ = self.persist_metadata_if_saved();
                self.confirm_and_finalize_relayed(
                    quote,
                    &spec.fee_amount,
                    BroadcastMode::PublicBroadcaster,
                    tx_hash,
                    None,
                    recovery_key,
                    used_url,
                    failover_attempts,
                    &proved.proved_operations,
                    report,
                )
                .await
            }

            BroadcastMode::RelayAdapt7702 => {
                let spec = relay7702_spec.as_ref().expect("validated 7702 spec");
                let (token, amount, to) =
                    require_single_spend(&chosen, &gas, "Deposits cannot use RelayAdapt7702.")?;
                let contract = hex_address(&spec.contract).expect("validated contract");
                let max_tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                let ephemeral = PrivateKeySigner::random();
                // Pre-sign EIP-7702 collision guard: verify target delegate has deployed bytecode
                // and the delegated account has no foreign 0xef0100 delegation or contract bytecode.
                broadcast::assert_safe_eip7702_delegation_target(&self.rpc, ephemeral.address(), contract).await?;
                let adapt_params = broadcast::compute_7702_adapt_params(max_tip, gas[0].max_fee, ephemeral.address());
                let (proved, tree, primary_nullifiers) = self
                    .prove_spend_guarded(token, amount, to, None, Some((contract, adapt_params)), None, &retry_req, report)
                    .await?;
                let calldata = proved.tx_data.input.input().ok_or_else(|| Failure::internal("7702 calldata"))?;
                let (expected_tx_hash, raw_tx) = broadcast::build_signed_eip7702_tx(
                    self.network.chain_id(), contract, calldata, max_tip, adapt_params, gas[0].limit, gas[0].max_fee, gas[0].priority_fee, &ephemeral,
                )?;
                let recovery_key = self
                    .commit_recovery_row(
                        &quote.action,
                        BroadcastMode::RelayAdapt7702,
                        tree,
                        primary_nullifiers,
                        Some(spec.builder_rpc.clone()),
                        Some(spec.max_coinbase_tip.clone()),
                        Some(format!("{expected_tx_hash:#x}")),
                        &proved.proved_operations,
                    )
                    .await?;
                report(Progress::Step { step: Step::Sending });
                let submitted = match broadcast::submit_eip7702_to_builder(spec, expected_tx_hash, &raw_tx).await {
                    Ok(hash) => hash,
                    Err(err) => {
                        if matches!(err.code, Code::Rejected) {
                            self.abort_recovery_row(&recovery_key, &proved.proved_operations).await;
                        }
                        return Err(err);
                    }
                };
                self.confirm_and_finalize_relayed(
                    quote,
                    &spec.max_coinbase_tip,
                    BroadcastMode::RelayAdapt7702,
                    submitted,
                    Some(&spec.builder_rpc),
                    recovery_key,
                    spec.builder_rpc.clone(),
                    0,
                    &proved.proved_operations,
                    report,
                )
                .await
            }
            BroadcastMode::LeanPcsBuilder | BroadcastMode::DaisugiProofWrapper => {
                Err(Failure::invalid_request(LEAN_PCS_MODE_ERR, "lean_pcs mode"))
            }
        }
    }

    async fn faucet(&mut self) -> Result<Snapshot, Failure> {
        if !self.network.is_test() {
            return Err(Failure::new(Code::NotTestChain, "The faucet only works on the test chain.", "faucet"));
        }
        let owner = self
            .keys
            .public
            .as_ref()
            .map(PrivateKeySigner::address)
            .ok_or_else(|| Failure::new(Code::ViewOnly, "A view-only wallet has no public address.", "faucet"))?;
        self.rpc.check_chain(self.network.chain_id()).await?;
        chain::faucet(
            self.rpc.primary(),
            owner,
            U256::from(FAUCET_ETH),
            self.network.usdc(),
            U256::from(FAUCET_USDC),
        )
        .await?;
        self.refresh(&quiet()).await
    }

    fn require_https_url(&self, url: &str, msg: &'static str, place: &'static str) -> Result<(), Failure> {
        if url.starts_with("https://") || (self.network.is_test() && url.starts_with("http://127.0.0.1:")) {
            Ok(())
        } else {
            Err(Failure::invalid_request(msg, place))
        }
    }

    fn validate_broadcast_options(
        &self,
        chosen: &Move,
        options: &BroadcastOptions,
    ) -> Result<ValidatedBroadcast, Failure> {
        let invalid = |msg, place| Failure::invalid_request(msg, place);
        match options.mode {
            BroadcastMode::SelfEoa => Ok((None, None, None)),
            BroadcastMode::PublicBroadcaster => {
                let spec = options.broadcaster.clone().ok_or_else(|| {
                    invalid("Choose a broadcaster before requesting a gasless quote.", "broadcaster")
                })?;
                self.require_https_url(&spec.url, "The broadcaster URL must use HTTPS.", "broadcaster url")?;
                let to = private_address(&spec.railgun_address, self.network.chain_id())?;
                let fee_token = hex_address(&spec.fee_token)
                    .ok_or_else(|| invalid("The broadcaster fee token is not valid.", "fee token"))?;
                let fee_amount = digits::<u128>(&spec.fee_amount)
                    .ok_or_else(|| invalid("The broadcaster fee is not valid.", "fee amount"))?;
                let max_cap = digits::<u128>(&spec.max_fee_cap)
                    .ok_or_else(|| invalid("The maximum fee cap is not valid.", "fee cap"))?;
                if fee_amount == 0 || fee_amount > max_cap {
                    return Err(Failure::rejected("The broadcaster's fee exceeds your maximum fee cap.", "broadcaster fee cap"));
                }
                if let Move::Spend { token, .. } = chosen && fee_token != *token {
                    return Err(invalid("The broadcaster fee must be paid in the token being sent.", "fee token match"));
                }
                for fb in &spec.fallback_broadcasters {
                    self.require_https_url(&fb.url, "Every fallback broadcaster URL must use HTTPS.", "fallback broadcaster url")?;
                    private_address(&fb.railgun_address, self.network.chain_id())?;
                }
                Ok((Some(FeeOutput { to, token: fee_token, amount: fee_amount }), Some(spec), None))
            }
            BroadcastMode::RelayAdapt7702 => {
                check_eip7702_live_allowed(self.network.is_test())?;
                let spec = options.relay_adapt_7702.clone().ok_or_else(|| {
                    invalid("Configure a RelayAdapt7702 contract and block builder RPC first.", "eip7702 config")
                })?;
                if hex_address(&spec.contract).is_none() {
                    return Err(invalid("The RelayAdapt7702 contract address is not valid.", "eip7702 contract"));
                }
                self.require_https_url(&spec.builder_rpc, "The block builder RPC must use HTTPS.", "eip7702 builder")?;
                let tip = digits::<u128>(&spec.max_coinbase_tip)
                    .ok_or_else(|| invalid("The EIP-7702 fee cap is not valid.", "eip7702 tip"))?;
                if tip == 0 {
                    return Err(invalid("The EIP-7702 fee cap must be greater than zero.", "eip7702 tip"));
                }
                Ok((None, None, Some(spec)))
            }
            BroadcastMode::LeanPcsBuilder | BroadcastMode::DaisugiProofWrapper => {
                Err(invalid(LEAN_PCS_MODE_ERR, "lean_pcs mode"))
            }
        }
    }

    async fn price_self_eoa_txs(
        &self,
        owner: Address,
        transactions: Vec<TransactionRequest>,
        gas: &[GasFigures],
        replace: Option<(u64, u128, u128)>,
    ) -> Result<(Vec<TransactionRequest>, u128, u128), Failure> {
        let (_, live_tip, live_base) = chain::fees_with_base(self.rpc.primary()).await?;
        let mut priced = Vec::with_capacity(transactions.len());
        let (mut final_max, mut final_tip) = (0u128, 0u128);
        for (tx, g) in transactions.into_iter().zip(gas) {
            let (mf, pf) = chain::reprice_for_broadcast(
                g.max_fee, g.priority_fee, live_base, live_tip, replace.map(|(_, pm, pt)| (pm, pt)),
            )?;
            if final_max == 0 {
                (final_max, final_tip) = (mf, pf);
            }
            priced.push(tx.from(owner).gas_limit(g.limit).max_fee_per_gas(mf).max_priority_fee_per_gas(pf));
        }
        Ok((priced, final_max, final_tip))
    }

    async fn submit_broadcaster(
        &self,
        spec: &BroadcasterSpec,
        tx: &TransactionRequest,
        nullifiers: &[String],
    ) -> Result<B256, Failure> {
        let target = tx_target_or(tx, self.network.config().railgun_smart_wallet);
        broadcast::submit_to_broadcaster(spec, self.network.chain_id(), target, tx, nullifiers).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn check_mode_fee_policy(
        &self,
        mode: BroadcastMode,
        chosen: &Move,
        owner: Address,
        network_fee: U256,
        broadcaster_spec: Option<&BroadcasterSpec>,
        relay7702_spec: Option<&crate::protocol::RelayAdapt7702Spec>,
        check_7702_cap: bool,
    ) -> Result<Option<OracleSanity>, Failure> {
        match mode {
            BroadcastMode::SelfEoa => {
                self.check_network_fee(chosen, owner, network_fee).await?;
                Ok(None)
            }
            BroadcastMode::PublicBroadcaster => {
                let spec = broadcaster_spec.expect("validated broadcaster spec");
                Ok(Some(self.verify_broadcaster_sanity(spec, network_fee).await?))
            }
            BroadcastMode::RelayAdapt7702 => {
                if check_7702_cap {
                    let spec = relay7702_spec.expect("validated 7702 spec");
                    let max_tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                    Failure::reject_if(
                        U256::from(max_tip) < network_fee,
                        "The EIP-7702 coinbase fee cap is lower than the estimated network fee.",
                        "eip7702 fee cap",
                    )?;
                }
                Ok(None)
            }
            BroadcastMode::LeanPcsBuilder | BroadcastMode::DaisugiProofWrapper => {
                Err(Failure::invalid_request(LEAN_PCS_MODE_ERR, "lean_pcs mode"))
            }
        }
    }

    async fn verify_broadcaster_sanity(
        &self,
        spec: &BroadcasterSpec,
        gas_ceiling: U256,
    ) -> Result<OracleSanity, Failure> {
        broadcast::check_broadcaster_fee_sanity(
            &self.rpc,
            self.network.oracle_feeds(),
            hex_address(&spec.fee_token).expect("validated fee token"),
            self.network.config().wrapped_base_token,
            self.network.usdc(),
            gas_ceiling,
            digits::<u128>(&spec.fee_amount).expect("validated fee"),
            digits::<u128>(&spec.max_fee_cap).expect("validated cap"),
        )
        .await
    }

    async fn protocol_fee_and_arrives(&self, chosen: &Move) -> Result<(u128, u128), Failure> {
        let fee = self.protocol_fee(chosen).await?;
        let arrives = chosen
            .amount()
            .checked_sub(fee)
            .ok_or_else(|| Failure::new(Code::Network, "The network gave a wrong answer.", "protocol fee"))?;
        Ok((fee, arrives))
    }

    async fn neutral_simulate(&self, tx: &TransactionRequest) -> Result<(), Failure> {
        chain::simulate(self.rpc.primary(), vec![tx.clone().from(NEUTRAL_RELAYER)]).await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn commit_recovery_row(
        &mut self,
        action: &Action,
        mode: BroadcastMode,
        tree: u32,
        nullifiers: Vec<String>,
        broadcaster_url: Option<String>,
        fee_cap: Option<String>,
        expected_tx_hash: Option<String>,
        ops: &[ProvedOperation],
    ) -> Result<String, Failure> {
        let key = self.state.recovery_row_key(tree, &nullifiers);
        self.meta.recovery_rows.insert(key.clone(), RecoveryRow {
            action: action.clone(), mode, tree, nullifiers, broadcaster_url, fee_cap,
            created_at_unix: unix_now(), expected_tx_hash, nonce: None, priority_fee: None,
        });
        if let Err(err) = self.persist_metadata_if_saved() {
            self.meta.recovery_rows.remove(&key);
            self.railgun.discard(ops).await;
            return Err(err);
        }
        Ok(key)
    }

    async fn rollback_self_eoa_row(&mut self, rkey: Option<&str>, retry_key: Option<&str>, prior: Option<RecoveryRow>, ops: &[ProvedOperation]) {
        if let (Some(rk), Some(mk), Some(old)) = (rkey, retry_key, prior) && rk == mk {
            self.meta.recovery_rows.insert(rk.to_owned(), old);
            let _ = self.persist_metadata_if_saved();
            self.railgun.discard(ops).await;
        } else if let Some(rk) = rkey { self.abort_recovery_row(rk, ops).await; } else { self.railgun.discard(ops).await; }
    }

    fn matching_retry_key(&self, action: &Action, mode: BroadcastMode, explicit: Option<&str>) -> Option<String> {
        explicit.map(str::to_owned).or_else(|| (mode == BroadcastMode::SelfEoa).then(||
            self.meta.recovery_rows.iter().find(|(_, r)| r.mode == BroadcastMode::SelfEoa && &r.action == action).map(|(k, _)| k.clone())
        ).flatten())
    }

    async fn active_replacement_target(&mut self, action: &Action, owner: Address, retry_key: Option<&str>) -> Option<(u64, u128, u128)> {
        let cand = self.stuck_self_eoa.as_ref().filter(|s| &s.action == action).map(|s| (s.nonce, s.max_fee, s.priority_fee)).or_else(||
            retry_key.and_then(|k| self.meta.recovery_rows.get(k)).filter(|r| r.mode == BroadcastMode::SelfEoa)
                .and_then(|r| Some((r.nonce?, r.fee_cap.as_deref()?.parse().ok()?, r.priority_fee.unwrap_or(1))))
        )?;
        if chain::latest_nonce(self.rpc.primary(), owner).await.ok()? == cand.0 { Some(cand) }
        else { if self.stuck_self_eoa.as_ref().is_some_and(|s| s.nonce == cand.0) { self.stuck_self_eoa = None; } None }
    }

    async fn discard_on_err<T>(&mut self, ops: &[ProvedOperation], res: Result<T, Failure>) -> Result<T, Failure> {
        if res.is_err() {
            self.railgun.discard(ops).await;
        }
        res
    }

    async fn abort_recovery_row(&mut self, key: &str, ops: &[ProvedOperation]) {
        self.meta.recovery_rows.remove(key);
        let _ = self.persist_metadata_if_saved();
        self.railgun.discard(ops).await;
    }

    async fn confirm_or_abort(
        &mut self,
        tx_hash: B256,
        secondary_rpc_url: Option<&str>,
        recovery_key: &str,
        ops: &[ProvedOperation],
    ) -> Result<B256, Failure> {
        match broadcast::confirm_dual_receipt(&self.rpc, secondary_rpc_url, tx_hash).await {
            Ok(hash) => Ok(hash),
            Err(err) => {
                if matches!(err.code, Code::Reverted) {
                    self.abort_recovery_row(recovery_key, ops).await;
                }
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize_sent(
        &mut self,
        quote: &Quote,
        fee_str: &str,
        transactions: Vec<String>,
        mode: BroadcastMode,
        recovery_key: Option<String>,
        broadcaster_used_url: Option<String>,
        broadcaster_failover_attempts: usize,
    ) -> Result<Sent, Failure> {
        if let Some(ref key) = recovery_key {
            self.meta.recovery_rows.remove(key);
        }
        if let Some(ref prev_key) = quote.retry_recovery_key {
            self.meta.recovery_rows.remove(prev_key);
        }
        if let Some(first_hash) = transactions.first() {
            self.record_action_activity(&quote.action, fee_str, first_hash, mode);
        }
        if recovery_key.is_some() {
            let _ = self.persist_metadata_if_saved();
        }
        let snapshot = self
            .refresh(&quiet())
            .await
            .map_err(|f| Failure::new(f.code, REFRESH_AFTER_SEND_ERR, f.place))?;
        Ok(Sent {
            transactions,
            snapshot,
            broadcast_mode: mode,
            recovery_key,
            broadcaster_used_url,
            broadcaster_failover_attempts,
        })
    }

    async fn any_nullifier_spent_hex(&self, tree: u32, hex_nfs: &[String]) -> Result<bool, Failure> {
        let parsed: Vec<B256> = hex_nfs.iter().filter_map(|s| s.parse::<B256>().ok()).collect();
        if parsed.is_empty() {
            return Ok(false);
        }
        broadcast::any_nullifier_spent_on_chain(
            self.rpc.primary(),
            self.network.config().railgun_smart_wallet,
            tree,
            &parsed,
        )
        .await
    }

    async fn ensure_retry_not_already_spent(&self, key: &str) -> Result<Vec<String>, Failure> {
        let row = self.meta.recovery_rows.get(key).ok_or_else(|| {
            Failure::invalid_request("No pending broadcast matches that recovery key.", "retry key")
        })?;
        Failure::reject_if(
            self.any_nullifier_spent_hex(row.tree, &row.nullifiers).await?,
            "An earlier broadcast already confirmed on-chain. Sync to see your balance.",
            "nullifier spent",
        )?;
        Ok(row.nullifiers.clone())
    }

    fn sender(&self) -> Result<PrivateKeySigner, Failure> {
        self.keys
            .public
            .clone()
            .ok_or_else(|| Failure::new(Code::ViewOnly, "This wallet is view-only and cannot send.", "view-only"))
    }

    async fn refresh(&mut self, report: &Report) -> Result<Snapshot, Failure> {
        let target = self.rpc.block_number().await?;
        self.sync_to(target, report).await?;
        self.prune_confirmed_recovery_rows().await;
        let block = self.railgun.synced_block();
        let snapshot = self.snapshot(block, target).await?;
        self.meta.recovery_complete = true;
        self.meta.snapshot_stale = false;
        self.last_snapshot = Some(snapshot.clone());
        self.save_state(&snapshot)?;
        Ok(snapshot)
    }

    async fn prune_confirmed_recovery_rows(&mut self) {
        if self.meta.recovery_rows.is_empty() {
            return;
        }
        let now = unix_now();
        let latest = match self.keys.public.as_ref() {
            Some(s) => chain::latest_nonce(self.rpc.primary(), s.address()).await.ok(),
            None => None,
        };
        let mut prune_keys = Vec::new();
        for (key, row) in &self.meta.recovery_rows {
            match self.any_nullifier_spent_hex(row.tree, &row.nullifiers).await {
                Ok(true) => {
                    prune_keys.push(key.clone());
                    continue;
                }
                Err(_) => continue,
                Ok(false) => {}
            }
            if row.mode == BroadcastMode::SelfEoa && row.nonce.zip(latest).is_some_and(|(n, l)| l > n) {
                prune_keys.push(key.clone());
                continue;
            }
            if let Some(txh_hex) = row.expected_tx_hash.as_deref()
                && let Ok(tx_hash) = txh_hex.parse::<B256>()
            {
                match self.rpc.transaction_receipt(tx_hash).await {
                    // Verified on-chain revert: safe to prune zombie InFlightBroadcast row.
                    Ok(Some(receipt)) if !receipt.status() => {
                        prune_keys.push(key.clone());
                    }
                    // No receipt after 1h and tx absent from mempool with unspent nullifiers: dropped tx.
                    Ok(None) if now.saturating_sub(row.created_at_unix) >= 3_600 => {
                        if matches!(self.rpc.primary().get_transaction_by_hash(tx_hash).await, Ok(None)) {
                            prune_keys.push(key.clone());
                        }
                    }
                    _ => {}
                }
            } else if row.nonce.is_none() && now.saturating_sub(row.created_at_unix) >= 3_600 {
                // Pre-tx-hash submission timeout: nullifiers confirmed unspent after 1h with no nonce/hash.
                prune_keys.push(key.clone());
            }
        }
        for key in prune_keys {
            self.meta.recovery_rows.remove(&key);
        }
    }

    fn save_state(&self, snapshot: &Snapshot) -> Result<(), Failure> {
        self.state.save(&self.meta.to_saved(self.railgun.checkpoint(), snapshot.clone()))
    }

    /// Atomically persists the current Merkle/POI checkpoint mid-sync so switching networks,
    /// cancelling, quitting, or transient Tor errors never reset sync progress back to 0.
    /// Flags `snapshot_stale = true` so reload never presents a stale/empty snapshot as current.
    fn save_checkpoint_progress(&mut self) {
        let synced = self.railgun.synced_block();
        if synced == 0 {
            return;
        }
        self.meta.snapshot_stale = true;
        let snapshot = self.last_snapshot.clone().unwrap_or(Snapshot {
            block: 0,
            private: Vec::new(),
            public: Vec::new(),
        });
        let _ = self.save_state(&snapshot);
    }

    fn persist_metadata_if_saved(&self) -> Result<(), Failure> {
        if let Some(snap) = &self.last_snapshot {
            self.save_state(snap)?;
        } else if let Some(mut saved) = self.state.load()? {
            self.meta.apply_metadata(&mut saved);
            self.state.save(&saved)?;
        } else {
            // Fresh unsynced wallet: still persist recovery rows, consumed quotes, and ephemeral vaults
            // so pre-broadcast state is never silently lost on crash before the first sync finishes.
            let initial = Snapshot {
                block: self.railgun.synced_block(),
                private: Vec::new(),
                public: Vec::new(),
            };
            let mut saved = self.meta.to_saved(self.railgun.checkpoint(), initial);
            saved.snapshot_stale = true;
            self.state.save(&saved)?;
        }
        Ok(())
    }

    fn reserve_clear_sign_binding(
        &mut self,
        scope: &str,
        binding: &crate::clear_sign::ClearSignReviewBinding,
    ) -> Result<String, Failure> {
        let key = crate::clear_sign::clear_sign_consumption_key(
            scope,
            self.network.chain_id(),
            binding,
        );
        Failure::reject_if(
            self.meta
                .consumed_quote_hashes
                .iter()
                .any(|k| k.eq_ignore_ascii_case(&key)),
            "This reviewed transaction was already submitted. Sync and check Activity before preparing a new transaction.",
            "clear_sign binding_replay",
        )?;
        self.meta.consumed_quote_hashes.push(key.clone());
        if let Err(err) = self.persist_metadata_if_saved() {
            self.meta.consumed_quote_hashes.pop();
            return Err(err);
        }
        Ok(key)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_clear_sign_outcome<T>(
        &mut self,
        binding_key: &str,
        prefix: &str,
        kind: &str,
        binding: &crate::clear_sign::ClearSignReviewBinding,
        fee_wei: String,
        result: Result<T, Failure>,
        extract: impl FnOnce(&T) -> (String, String, String),
    ) -> Result<T, Failure> {
        let mut push_act = |tx_hash: String, summary: String, act_status: &str| {
            self.push_activity_with_status(
                prefix,
                kind,
                binding.human_intent.asset_symbol.clone(),
                binding.human_intent.amount_decimal.clone(),
                fee_wei.clone(),
                unix_now() as i64,
                tx_hash,
                summary,
                BroadcastMode::SelfEoa,
                act_status,
            );
        };
        let out = match result {
            Ok(resp) => {
                let (status, tx_hash, summary) = extract(&resp);
                let act_status = match status.as_str() {
                    "confirmed" => "confirmed",
                    "reverted" => "failed",
                    _ => "pending",
                };
                push_act(tx_hash, summary, act_status);
                Ok(resp)
            }
            Err(err) => {
                let broadcast_ambiguous = matches!(err.code, Code::Network)
                    && matches!(
                        err.place,
                        "clear_sign broadcast_outcome_unknown" | "eth_sendRawTransaction"
                    );
                if broadcast_ambiguous {
                    let tx_hash = err
                        .message
                        .split("tx ")
                        .nth(1)
                        .and_then(|s| {
                            s.split(|c: char| !c.is_ascii_hexdigit() && c != 'x' && c != 'X').next()
                        })
                        .filter(|s| s.len() == 66 && s.starts_with("0x"))
                        .unwrap_or("")
                        .to_owned();
                    let summary = format!(
                        "{} (outcome unknown — check on-chain before retrying)",
                        binding.human_intent.action_summary
                    );
                    push_act(tx_hash, summary, "pending");
                } else {
                    self.meta
                        .consumed_quote_hashes
                        .retain(|k| !k.eq_ignore_ascii_case(binding_key));
                }
                Err(err)
            }
        };
        let _ = self.persist_metadata_if_saved();
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn push_activity(
        &mut self,
        prefix: &str,
        kind: &str,
        token_symbol: String,
        amount_decimal: String,
        fee_decimal: String,
        timestamp_unix: i64,
        tx_hash: String,
        counterparty_label: String,
        broadcast_mode: BroadcastMode,
    ) {
        self.push_activity_with_status(
            prefix,
            kind,
            token_symbol,
            amount_decimal,
            fee_decimal,
            timestamp_unix,
            tx_hash,
            counterparty_label,
            broadcast_mode,
            "confirmed",
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn push_activity_with_status(
        &mut self,
        prefix: &str,
        kind: &str,
        token_symbol: String,
        amount_decimal: String,
        fee_decimal: String,
        timestamp_unix: i64,
        tx_hash: String,
        counterparty_label: String,
        broadcast_mode: BroadcastMode,
        status: &str,
    ) {
        let idx = self.meta.activity_history.len();
        self.meta.activity_history.push(ActivityEntry {
            id: format!("{prefix}-{timestamp_unix}-{idx}"),
            kind: kind.to_owned(),
            token_symbol,
            amount_decimal,
            fee_decimal,
            status: status.to_owned(),
            timestamp_unix,
            tx_hash,
            counterparty_label,
            broadcast_mode,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn push_ephemeral_vault(
        &mut self,
        address_index: u32,
        ephemeral_address: String,
        target: String,
        destination_chain_id: u64,
        token_symbol: String,
        funded_amount_decimal: String,
        quote_sha256: String,
        funding_tx_hash: String,
        destination_deposit_address: Option<String>,
        created_at_unix: i64,
        status: &str,
        activation_status: Option<&str>,
    ) -> usize {
        let idx = self.meta.ephemeral_vaults.len();
        self.meta.ephemeral_vaults.push(EphemeralVaultRecord {
            address_index,
            ephemeral_address,
            target,
            destination_chain_id,
            token_symbol,
            funded_amount_decimal,
            quote_sha256,
            funding_tx_hash,
            destination_deposit_address,
            activation_tx_hash: None,
            activation_status: activation_status.map(str::to_owned),
            created_at_unix,
            status: status.to_owned(),
            sweep_tx_hash: None,
        });
        idx
    }

    fn record_action_activity(
        &mut self,
        action: &Action,
        fee_units_str: &str,
        tx_hash: &str,
        mode: BroadcastMode,
    ) {
        let (kind, token_opt, amt_str, counterparty) = match action {
            Action::Deposit { token, amount } => ("shield", token.as_deref(), amount.as_str(), "Shielded pool"),
            Action::Send { token, amount, to } => ("privateTransfer", token.as_deref(), amount.as_str(), to.as_str()),
            Action::Withdraw { token, amount, to } => ("unshield", token.as_deref(), amount.as_str(), to.as_str()),
        };
        let (sym, dec) = self.token_symbol_and_decimals(token_opt);
        let amt = amt_str.parse::<u128>().unwrap_or(0);
        let fee = fee_units_str.parse::<u128>().unwrap_or(0);
        self.push_activity(
            "act",
            kind,
            sym,
            format_units_decimal(amt, dec),
            format_units_decimal(fee, dec),
            unix_now() as i64,
            tx_hash.to_owned(),
            counterparty.to_owned(),
            mode,
        );
    }

    fn known_token_meta(&self, addr: Address) -> Option<(String, u8)> {
        if addr == self.network.usdc() {
            Some(("USDC".to_owned(), 6))
        } else if addr == self.network.config().wrapped_base_token {
            Some(("WETH".to_owned(), 18))
        } else {
            self.meta.tokens.get(&addr).map(|m| (m.symbol.clone(), m.decimals))
        }
    }

    fn token_symbol_and_decimals(&self, token_hex: Option<&str>) -> (String, u8) {
        let Some(raw) = token_hex else {
            return ("ETH".to_owned(), 18);
        };
        raw.parse::<Address>()
            .ok()
            .and_then(|addr| self.known_token_meta(addr))
            .unwrap_or_else(|| ("USDC".to_owned(), 6))
    }

    // MARK: - Phase 2 Read Models

    async fn refresh_ppv2_stats(&mut self, head_block: Option<u64>, now: i64) -> Option<PoolStatsSnapshot> {
        let rpc_primary = self.rpc.primary().clone();
        let chain_id = self.network.chain_id();
        let pp = self.pp_live.as_mut()?;
        let asp_leaves = (pp.asp_leaf_count() > 0).then(|| pp.asp_leaf_count());
        let stats = match head_block {
            Some(block) => {
                phase2_views::scan_privacy_pools_v2_stats(
                    &rpc_primary,
                    pp.manifest(),
                    block,
                    now,
                    asp_leaves,
                    pp.notes_records(),
                )
                .await
            }
            None => phase2_views::build_ppv2_fallback_stats(chain_id, 0, now, asp_leaves, pp.notes_records()),
        };
        pp.set_cached_pool_stats(stats.clone());
        Some(stats)
    }

    async fn pool_stats(&mut self, protocol: Option<&str>) -> Result<PoolStatsSnapshot, Failure> {
        let now = unix_now() as i64;
        let want_ppv2 = protocol.is_some_and(|p| p.eq_ignore_ascii_case("privacy_pools_v2"))
            || !self.network.has_railgun_pool();
        if want_ppv2 {
            let head = self.rpc.block_number().await.ok();
            if let Some(stats) = self.refresh_ppv2_stats(head, now).await {
                return Ok(stats);
            }
            return Ok(phase2_views::build_pool_stats(self.network.chain_id(), now, &self.meta.activity_history));
        }
        if let Ok(head_block) = self.rpc.block_number().await {
            let cfg = self.network.config();
            let scanned = phase2_views::scan_onchain_pool_stats(
                self.rpc.primary(),
                cfg.railgun_smart_wallet,
                self.network.chain_id(),
                cfg.deployment_block,
                head_block,
                now,
                self.network.usdc(),
                cfg.wrapped_base_token,
                &self.meta.activity_history,
            )
            .await;
            self.meta.cached_pool_stats = Some(scanned.clone());
            let _ = self.persist_metadata_if_saved();
            return Ok(scanned);
        }
        if let Some(cached) = &self.meta.cached_pool_stats {
            return Ok(cached.clone());
        }
        Ok(phase2_views::build_pool_stats(self.network.chain_id(), now, &self.meta.activity_history))
    }

    async fn notes_and_utxos(&mut self) -> crate::protocol::NotesSnapshot {
        let addr = self.keys.railgun.address();
        let unspent = self.railgun.notes(addr).await;
        let spent = self.railgun.spent_notes(addr);
        let in_flight_nfs: BTreeSet<String> = self
            .meta
            .recovery_rows
            .values()
            .flat_map(|r| r.nullifiers.iter().map(|nf| nf.to_ascii_lowercase()))
            .collect();
        let locked_utxos: BTreeSet<(u32, u32)> = self
            .railgun
            .unspent_note_nullifiers(addr)
            .into_iter()
            .filter_map(|(pos, nf)| in_flight_nfs.contains(&nf.to_ascii_lowercase()).then_some(pos))
            .collect();
        phase2_views::build_notes_snapshot(
            self.network.chain_id(),
            self.railgun.synced_block(),
            unix_now() as i64,
            &unspent,
            &spent,
            self.last_snapshot.as_ref(),
            &self.meta.tokens,
            &self.meta.recovery_rows,
            &locked_utxos,
        )
    }

    // MARK: - Phase 3 Verified Private Swaps & 1-Click Private AI Funding

    async fn read_chainlink_feeds(
        &self,
    ) -> Result<(broadcast::ChainlinkReading, broadcast::ChainlinkReading, i64), Failure> {
        let (eth, usdc, block_ts) =
            broadcast::read_eth_usdc_feeds(&self.rpc, self.network.oracle_feeds()).await?;
        Ok((eth, usdc, block_ts as i64))
    }

    fn build_oracle_ref(
        &self,
        feed_addr: Address,
        pair_label: String,
        rate_str: String,
        eth: &broadcast::ChainlinkReading,
        usdc: &broadcast::ChainlinkReading,
    ) -> ChainlinkOracleReference {
        let reading = if feed_addr == usdc.feed { usdc } else { eth };
        let heartbeat_seconds = self.network.oracle_feeds().max_age_for_feed(feed_addr) as i64;
        ChainlinkOracleReference {
            feed_address: feed_addr.to_checksum(None),
            pair_label,
            reference_rate_decimal: rate_str,
            updated_at_unix: reading.updated_at as i64,
            heartbeat_seconds,
            round_id: Some(reading.round_id.to_string()),
        }
    }

    fn allocate_ephemeral_recipient(
        &mut self,
        req: &crate::protocol::AllocateEphemeralRecipientRequest,
    ) -> Result<crate::protocol::AllocatedEphemeralResponse, Failure> {
        let main_eoa = self.sender()?.address();
        let (idx, signer) = self.next_fresh_ephemeral(main_eoa, None, "allocate ephemeral")?;
        let addr = signer.address();
        let checksummed = addr.to_checksum(None);
        let purpose = req.purpose.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("withdraw").to_owned();
        let label = req.destination_label.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&purpose).to_owned();
        let now = unix_now() as i64;
        self.meta.used_ephemeral_addresses.push(format!("{addr:#x}"));
        self.meta.next_ephemeral_index = self.meta.next_ephemeral_index.max(idx.saturating_add(1));
        let target_chain = req.chain_id.unwrap_or_else(|| self.network.chain_id());
        self.push_ephemeral_vault(
            idx, checksummed.clone(), label, target_chain, String::new(), "0".into(),
            String::new(), String::new(), None, now, "allocated_unfunded", None,
        );
        self.persist_metadata_if_saved()?;
        Ok(crate::protocol::AllocatedEphemeralResponse { address_index: idx, address: checksummed, purpose })
    }

    fn next_fresh_ephemeral(
        &self,
        main_eoa: Address,
        exclude: Option<Address>,
        place: &'static str,
    ) -> Result<(u32, PrivateKeySigner), Failure> {
        let mut idx = self.meta.next_ephemeral_index;
        loop {
            let candidate = self
                .keys
                .derive_ephemeral_signer(idx)
                .ok_or_else(|| Failure::internal(place))?;
            let addr = candidate.address();
            let lower = format!("{addr:#x}");
            let reserved_pending = self.pending_ai_fund_quotes.values().any(|q| {
                q.address_index == idx || q.fresh_ephemeral_address.eq_ignore_ascii_case(&lower)
            });
            let recorded_vault = self.meta.ephemeral_vaults.iter().any(|v| {
                v.address_index == idx || v.ephemeral_address.eq_ignore_ascii_case(&lower)
            });
            if addr != main_eoa
                && exclude != Some(addr)
                && !reserved_pending
                && !recorded_vault
                && !self.meta.used_ephemeral_addresses.iter().any(|u| u.eq_ignore_ascii_case(&lower))
            {
                return Ok((idx, candidate));
            }
            idx = idx.checked_add(1).ok_or_else(|| Failure::internal("ephemeral index overflow"))?;
        }
    }

    async fn read_ephemeral_balances(&self, addr: Address, at: BlockId) -> (u128, u128, u128, bool) {
        read_ephemeral_balances_with(&self.rpc, self.network.usdc(), self.network.config().wrapped_base_token, addr, at).await
    }

    async fn erc20_u128_checked(&self, token: Address, owner: Address, at: BlockId) -> Option<u128> {
        self.rpc
            .read_required(token, Erc20::balanceOfCall { owner }, at)
            .await
            .ok()
            .and_then(|v| u128::try_from(v).ok())
    }

    async fn sponsor_ephemeral_gas_if_needed(
        &self,
        ephemeral_addr: Address,
        eth_units: u128,
        insufficient_msg: &'static str,
        place: &'static str,
    ) -> Result<bool, Failure> {
        if eth_units >= self.ephemeral_gas_thresholds().0 {
            return Ok(false);
        }
        if let Some(ai_url) = self.network.test_chain().and_then(|t| t.ai_fund_url.as_deref()) {
            phase3_swap_ai::request_testchain_sweep_sponsor(ai_url, &ephemeral_addr.to_checksum(None))
                .await?;
            Ok(true)
        } else {
            Err(Failure::new(Code::InsufficientFunds, insufficient_msg, place))
        }
    }

    async fn simulate_price_and_submit(
        &self,
        signer: &PrivateKeySigner,
        txs: Vec<TransactionRequest>,
        min_gas: u64,
        report: &Report,
    ) -> Result<Vec<B256>, Failure> {
        let gas_used = chain::simulate(self.rpc.primary(), txs.clone()).await?;
        let (max_fee, priority_fee) = chain::fees(self.rpc.primary()).await?;
        let priced = txs
            .into_iter()
            .zip(gas_used)
            .map(|(tx, used)| {
                tx.with_gas_limit(used.saturating_add(used / 4).max(min_gas))
                    .with_max_fee_per_gas(max_fee)
                    .with_max_priority_fee_per_gas(priority_fee)
            })
            .collect();
        self.submit(signer, priced, report).await
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_phase3_quote_inputs(
        &self,
        source_chain_id: u64,
        max_slippage_bps: u32,
        amount_decimal: &str,
        chain_msg: &'static str,
        chain_place: &'static str,
        slippage_place: &'static str,
        amount_place: &'static str,
    ) -> Result<u128, Failure> {
        Failure::reject_any(&[
            (!self.network.is_test() && source_chain_id != self.network.chain_id(), chain_msg, chain_place),
            (max_slippage_bps == 0 || max_slippage_bps > HARD_MAX_SLIPPAGE_BPS, "Requested slippage exceeds the 3.00% safety ceiling.", slippage_place),
        ])?;
        let amount_e8 = parse_decimal_to_units(amount_decimal, 8)?;
        if amount_e8 == 0 {
            return Err(Failure::new(Code::InvalidAmount, "The amount must be more than zero.", amount_place));
        }
        Ok(amount_e8)
    }

    async fn prepare_phase3_execute(&mut self) -> Result<(Address, i64), Failure> {
        crate::privacy_rail::ensure_recovery_complete(self.meta.recovery_complete)?;
        let main_eoa = self.sender()?.address();
        self.rpc.check_chain(self.network.chain_id()).await?;
        let block = self.rpc.block_number().await?;
        let now_unix = self.rpc.block_timestamp(block).await? as i64;
        self.sweep_expired_phase3_quotes(now_unix);
        Ok((main_eoa, now_unix))
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_live_phase3_gate(
        &self,
        mainnet_msg: &'static str,
        mainnet_place: &'static str,
        chain_mismatch: bool,
        mismatch_msg: &'static str,
        mismatch_place: &'static str,
        gasless_msg: &'static str,
        gasless_place: &'static str,
    ) -> Result<(), Failure> {
        if self.network.is_test() {
            return Ok(());
        }
        Failure::reject_any(&[
            (!real_rails::execution_allowed_on_chain(self.network.chain_id()), mainnet_msg, mainnet_place),
            (chain_mismatch, mismatch_msg, mismatch_place),
        ])?;
        Err(Failure::rejected(gasless_msg, gasless_place))
    }

    fn update_vault(&mut self, idx: usize, f: impl FnOnce(&mut EphemeralVaultRecord)) {
        if let Some(vault) = self.meta.ephemeral_vaults.get_mut(idx) {
            f(vault);
        }
    }

    async fn private_swap_quote(
        &mut self,
        req: &PrivateSwapQuoteRequest,
    ) -> Result<PrivateSwapQuote, Failure> {
        self.sender()?;
        let sell_e8 = self.validate_phase3_quote_inputs(
            req.source_chain_id,
            req.max_slippage_bps,
            &req.sell_amount_decimal,
            "The requested swap source chain does not match the active wallet network.",
            "swap source chain",
            "swap slippage",
            "swap amount",
        )?;
        if let Some(recipient) = &req.recipient_address {
            phase3_swap_ai::require_eip55_address(recipient, "swap recipient")?;
        }

        self.rpc.check_chain(self.network.chain_id()).await?;
        let (eth_reading, usdc_reading, now_unix) = self.read_chainlink_feeds().await?;
        let (rate_e8, pair_label, feed_addr) =
            compute_pair_rate_e8(&req.sell_token_symbol, &req.buy_token_symbol, &eth_reading, &usdc_reading)?;

        let rail = req
            .preferred_rail
            .as_deref()
            .map(str::to_ascii_lowercase)
            .filter(|r| matches!(r.as_str(), "cow" | "across" | "cctp" | "direct"))
            .unwrap_or_else(|| {
                if req.source_chain_id == req.destination_chain_id { "cow" } else { "across" }.to_owned()
            });
        let isolated_circuit = resolve_tor_circuit("cloak-swap", crate::http::has_active_proxy(), self.network.is_test())?;
        let http_scope = isolated_circuit.as_deref().unwrap_or("direct-swap");
        let quote_id = random_id("swap-q")?;

        let oracle_expected_e8 = sell_e8.saturating_mul(rate_e8) / 100_000_000;
        let mut across_buy_addr: Option<Address> = None;
        let mut upstream_valid_until: Option<i64> = None;
        let finish_live = |expected_units: u128, ext_fee: u128, railgun_fee: u128, sell_dec: u8, buy_dec: u8, router: Address| {
            let expected_dec = format_units_decimal(expected_units, buy_dec);
            let impact_bps = compute_swap_price_impact_bps(
                parse_decimal_to_units(&expected_dec, 8).unwrap_or(0),
                oracle_expected_e8,
            );
            (
                expected_dec,
                format_units_decimal(railgun_fee.saturating_add(ext_fee), sell_dec),
                impact_bps,
                router.to_checksum(None),
                buy_dec,
            )
        };
        let (expected_buy_dec, fee_dec, price_impact_bps, router_addr, buy_precision_dec) =
            if let Some(swap_url) = self.network.test_chain().and_then(|t| t.swap_url.as_deref()) {
                let ext = phase3_swap_ai::fetch_external_swap_quote(
                    swap_url,
                    http_scope,
                    &ExternalSwapQuoteRequest {
                        rail: &rail,
                        source_chain_id: req.source_chain_id,
                        destination_chain_id: req.destination_chain_id,
                        sell_token: &req.sell_token_symbol,
                        buy_token: &req.buy_token_symbol,
                        sell_amount_decimal: &req.sell_amount_decimal,
                        max_slippage_bps: req.max_slippage_bps,
                    },
                )
                .await?;
                (ext.expected_buy_amount_decimal, ext.fee_decimal, ext.price_impact_bps, ext.router_address, 8u8)
            } else if rail == "cow" && real_rails::cow_api_base(req.source_chain_id).is_some() {
                let (sell_addr, sell_dec, railgun_fee, net_sell) = self.resolve_net_sell_units(
                    &req.sell_token_symbol, req.sell_token_address.as_deref(), &req.sell_amount_decimal,
                )?;
                let (buy_addr, buy_dec) = self.resolve_token_by_symbol_or_addr(
                    &req.buy_token_symbol, req.buy_token_address.as_deref(),
                )?;
                // Throwaway preview address avoids revealing HD ephemeral address to CoW orderbook.
                let preview = PrivateKeySigner::random().address();
                let receiver = req.recipient_address.as_deref().and_then(hex_address).unwrap_or(preview);
                let cow = real_rails::fetch_cow_quote(
                    req.source_chain_id, http_scope, preview, receiver, sell_addr, buy_addr, net_sell,
                )
                .await?;
                let buy_u128 = cow.quote.buy_amount.parse::<u128>()
                    .map_err(|_| Failure::network("cow quote buy_amount"))?;
                let fee_u128 = cow.quote.fee_amount.parse::<u128>()
                    .map_err(|_| Failure::network("cow quote fee_amount"))?;
                upstream_valid_until = (cow.quote.valid_to > 0).then_some(i64::from(cow.quote.valid_to));
                finish_live(buy_u128, fee_u128, railgun_fee, sell_dec, buy_dec, real_rails::COW_VAULT_RELAYER)
            } else if rail == "across"
                && let Some(spoke_pool) = real_rails::across_spoke_pool(req.source_chain_id)
            {
                if phase3_swap_ai::normalize_token_sym(&req.sell_token_symbol)
                    != phase3_swap_ai::normalize_token_sym(&req.buy_token_symbol)
                {
                    return Err(Failure::invalid_request(
                        "Across v3 bridges like-for-like assets (e.g. USDC -> USDC or ETH -> ETH). Swap on the source chain first.",
                        "across cross-asset",
                    ));
                }
                let (sell_addr, sell_dec, railgun_fee, net_sell) = self.resolve_net_sell_units(
                    &req.sell_token_symbol, req.sell_token_address.as_deref(), &req.sell_amount_decimal,
                )?;
                let (buy_addr, buy_dec) = resolve_destination_chain_token(
                    req.destination_chain_id, &req.buy_token_symbol, req.buy_token_address.as_deref(),
                )?;
                let across = real_rails::fetch_across_suggested_fees(
                    http_scope, req.source_chain_id, req.destination_chain_id, sell_addr, buy_addr, net_sell,
                )
                .await?;
                let relay_fee = across.total_relay_fee.total.parse::<u128>()
                    .map_err(|_| Failure::network("across relay_fee"))?;
                upstream_valid_until = across.fill_deadline.trim().parse::<i64>().ok().filter(|&v| v > 0);
                across_buy_addr = Some(buy_addr);
                finish_live(net_sell.saturating_sub(relay_fee), relay_fee, railgun_fee, sell_dec, buy_dec, spoke_pool)
            } else {
                let fee_e8 = sell_e8.saturating_mul(30).div_ceil(10_000);
                let expected_e8 = sell_e8.saturating_sub(fee_e8).saturating_mul(rate_e8) / 100_000_000;
                let router = self
                    .network
                    .test_chain()
                    .and_then(|t| t.swap_router)
                    .or_else(|| real_rails::across_spoke_pool(req.source_chain_id))
                    .unwrap_or(chains::COW_VAULT_RELAYER)
                    .to_checksum(None);
                (format_units_decimal(expected_e8, 8), format_units_decimal(fee_e8, 8), 10, router, 8u8)
            };

        let expected_units = parse_decimal_to_units(&expected_buy_dec, buy_precision_dec)?;
        let min_buy_units = phase3_swap_ai::apply_slippage_bps(expected_units, req.max_slippage_bps);
        let oracle = self.build_oracle_ref(
            feed_addr,
            pair_label,
            format_units_decimal(rate_e8, 8),
            &eth_reading,
            &usdc_reading,
        );

        let mut quote = PrivateSwapQuote {
            quote_id: quote_id.clone(),
            rail,
            source_chain_id: req.source_chain_id,
            destination_chain_id: req.destination_chain_id,
            sell_token_symbol: req.sell_token_symbol.to_uppercase(),
            sell_token_address: req.sell_token_address.clone(),
            buy_token_symbol: req.buy_token_symbol.to_uppercase(),
            buy_token_address: across_buy_addr
                .map(|addr| addr.to_checksum(None))
                .or_else(|| req.buy_token_address.clone()),
            sell_amount_decimal: req.sell_amount_decimal.trim().to_owned(),
            expected_buy_amount_decimal: expected_buy_dec,
            min_buy_amount_decimal: format_units_decimal(min_buy_units, buy_precision_dec),
            fee_decimal: fee_dec,
            slippage_bps: req.max_slippage_bps,
            price_impact_bps,
            chainlink_oracle: oracle,
            isolated_tor_circuit_id: isolated_circuit,
            router_address: Some(router_addr),
            recipient_address: req.recipient_address.clone(),
            expires_at_unix: clamp_quote_expiry_unix(now_unix, upstream_valid_until),
            exact_quote_sha256: String::new(),
        };
        quote.exact_quote_sha256 = compute_swap_quote_sha256(&quote);
        verify_swap_quote(req, &quote, now_unix, &self.meta.consumed_quote_hashes)?;
        self.sweep_expired_phase3_quotes(now_unix);
        self.pending_swap_quotes.insert(quote_id, quote.clone());
        Ok(quote)
    }

    async fn private_swap_execute(
        &mut self,
        req: &PrivateSwapExecuteRequest,
        report: &Report,
    ) -> Result<PrivateSwapExecuteResponse, Failure> {
        let (_, now_unix) = self.prepare_phase3_execute().await?;
        let quote = self.pending_swap_quotes.get(&req.quote_id).cloned().ok_or_else(|| {
            Failure::rejected(
                "That swap quote is missing or already consumed. Request a fresh quote.",
                "swap missing",
            )
        })?;
        verify_swap_execute(req, &quote, now_unix, &self.meta.consumed_quote_hashes)?;

        let router_str = quote
            .router_address
            .as_deref()
            .ok_or_else(|| Failure::rejected("Swap quote has no router address.", "swap router"))?;
        let router = phase3_swap_ai::require_eip55_address(router_str, "swap router")?;
        let (sell_token_addr, sell_decimals) = self.resolve_token_by_symbol_or_addr(
            &quote.sell_token_symbol,
            quote.sell_token_address.as_deref(),
        )?;
        let sell_units = parse_decimal_to_units(&quote.sell_amount_decimal, sell_decimals)?;
        self.ensure_live_phase3_gate(
            "Live mainnet private swap execution is preview-only and disabled in this release.",
            "swap mainnet gate",
            quote.source_chain_id != self.network.chain_id(),
            "Swap quote source chain does not match the active wallet network.",
            "swap source chain",
            "Live-chain private swaps require an atomic RelayAdapt / gasless broadcaster rail; refusing to leak your main public EOA or strand an unfunded ephemeral signer.",
            "swap gasless rail required",
        )?;

        // Single-use consumption persisted BEFORE broadcast so replay is impossible even after crash.
        self.pending_swap_quotes.remove(&req.quote_id);
        self.meta.consumed_quote_hashes.push(quote.exact_quote_sha256.clone());
        self.persist_metadata_if_saved()?;

        let circuit_id = quote
            .isolated_tor_circuit_id
            .clone()
            .unwrap_or_else(|| "swap-direct".to_owned());

        let (tx_hash, mode) = self
            .execute_testchain_unshield(sell_token_addr, sell_units, router, report)
            .await?;
        if let Some(swap_url) = self.network.test_chain().and_then(|t| t.swap_url.as_deref()) {
            let execute_url = format!("{}/execute", swap_url.trim_end_matches('/'));
            let recipient = quote.recipient_address.as_deref().unwrap_or(router_str);
            let _settled = phase3_swap_ai::post_isolated_swap_execute(
                &execute_url,
                &circuit_id,
                &ExternalSwapExecutePayload {
                    quote_id: &quote.quote_id,
                    exact_quote_sha256: &quote.exact_quote_sha256,
                    tx_hash: &tx_hash,
                    sell_token: &quote.sell_token_symbol,
                    buy_token: &quote.buy_token_symbol,
                    sell_amount_decimal: &quote.sell_amount_decimal,
                    min_buy_amount_decimal: &quote.min_buy_amount_decimal,
                    recipient,
                    isolated_tor_circuit_id: &circuit_id,
                },
            )
            .await?;
        }

        self.push_activity(
            "swap",
            "privateTransfer",
            quote.sell_token_symbol.clone(),
            quote.sell_amount_decimal.clone(),
            quote.fee_decimal.clone(),
            now_unix,
            tx_hash.clone(),
            format!("{} ({} -> {})", quote.rail, quote.sell_token_symbol, quote.buy_token_symbol),
            mode,
        );
        let _ = self.refresh(&quiet()).await;

        Ok(PrivateSwapExecuteResponse {
            quote_id: quote.quote_id,
            exact_quote_sha256: quote.exact_quote_sha256,
            tx_hash,
            status: "confirmed".to_owned(),
            submitted_at_unix: now_unix,
        })
    }

    async fn private_ai_fund_quote(
        &mut self,
        req: &PrivateAIFundingQuoteRequest,
    ) -> Result<PrivateAIFundingQuote, Failure> {
        let main_eoa = self.sender()?.address();
        if !req.require_isolated_tor_circuit {
            return Err(Failure::rejected("Private AI funding requires an isolated Tor circuit.", "ai tor required"));
        }
        let Some(circuit_id) = resolve_tor_circuit("cloak-ai-fund", crate::http::has_active_proxy(), self.network.is_test())? else {
            return Err(Failure::rejected("Private AI funding requires an active Tor proxy for circuit isolation.", "ai tor required"));
        };
        let src_e8 = self.validate_phase3_quote_inputs(
            req.source_chain_id,
            req.max_slippage_bps,
            &req.source_amount_decimal,
            "The requested funding source chain does not match the active wallet network.",
            "ai source chain",
            "ai slippage",
            "ai amount",
        )?;
        let (canonical_target, dest_chain_id, dest_symbol, rail) = normalize_ai_target(&req.target)?;

        let destination_deposit_address = if let Some(raw_dest) = req
            .destination_deposit_address
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let parsed = phase3_swap_ai::require_eip55_address(raw_dest, "ai destination")?;
            if parsed == main_eoa {
                return Err(Failure::rejected(
                    "AI provider destination address cannot equal your main public wallet address.",
                    "ai destination eoa",
                ));
            }
            Some(parsed.to_checksum(None))
        } else {
            None
        };

        self.rpc.check_chain(self.network.chain_id()).await?;
        let (eth_reading, usdc_reading, now_unix) = self.read_chainlink_feeds().await?;
        self.sweep_expired_phase3_quotes(now_unix);
        let exclude_dest = destination_deposit_address.as_deref().and_then(hex_address);
        let (idx, fresh_signer) = self.next_fresh_ephemeral(main_eoa, exclude_dest, "ephemeral hd")?;
        let fresh_addr = fresh_signer.address();
        // Reserve monotonic ephemeral index on quote issuance so concurrent/repeated quotes
        // can never derive the same ephemeral HD address.
        self.meta.next_ephemeral_index = self.meta.next_ephemeral_index.max(idx.saturating_add(1));
        let (rate_e8, pair_label, feed_addr) =
            compute_pair_rate_e8(&req.source_token_symbol, dest_symbol, &eth_reading, &usdc_reading)?;
        let eth_usd_e8: u128 = eth_reading.answer.try_into().unwrap_or(0);
        let usdc_usd_e8: u128 = usdc_reading.answer.try_into().unwrap_or(100_000_000);

        let fee_e8 = src_e8.saturating_mul(50).div_ceil(10_000);
        if fee_e8.saturating_mul(10_000) / src_e8 > u128::from(HARD_MAX_FEE_RATIO_BPS) {
            return Err(Failure::rejected("Total funding fee exceeds the 15.00% safety ceiling.", "ai fee ceiling"));
        }
        let expected_dest_e8 = src_e8.saturating_sub(fee_e8).saturating_mul(rate_e8) / 100_000_000;
        let min_received_e8 = phase3_swap_ai::apply_slippage_bps(expected_dest_e8, req.max_slippage_bps);
        if min_received_e8 == 0 {
            return Err(Failure::rejected("That amount is too small after fees and slippage.", "ai min zero"));
        }
        let usd_rate = if dest_symbol == "ETH" { eth_usd_e8 } else { usdc_usd_e8 };
        let estimated_usd_e8 = expected_dest_e8.saturating_mul(usd_rate) / 100_000_000;

        let rate_str = format_units_decimal(rate_e8, 8);
        let oracle = self.build_oracle_ref(feed_addr, pair_label, rate_str.clone(), &eth_reading, &usdc_reading);
        let quote_id = random_id("ai-fund-q")?;
        let src_upper = req.source_token_symbol.to_uppercase();
        let route_summary = match &destination_deposit_address {
            Some(dest) => format!("Shielded {src_upper} -> {rail} -> fresh ephemeral #{idx} -> provider deposit {dest}"),
            None => format!("Shielded {src_upper} -> {rail} -> fresh one-time {dest_symbol} ephemeral address (index #{idx})"),
        };

        let mut quote = PrivateAIFundingQuote {
            quote_id: quote_id.clone(),
            target: canonical_target.to_owned(),
            source_chain_id: req.source_chain_id,
            destination_chain_id: dest_chain_id,
            source_token_symbol: src_upper,
            source_token_address: req.source_token_address.clone(),
            source_amount_decimal: req.source_amount_decimal.trim().to_owned(),
            destination_token_symbol: dest_symbol.to_owned(),
            fresh_ephemeral_address: fresh_addr.to_checksum(None),
            destination_deposit_address,
            address_index: idx,
            isolated_tor_circuit_id: circuit_id,
            route_summary,
            estimated_ai_credits_usd: format_units_decimal(estimated_usd_e8, 8),
            min_received_decimal: format_units_decimal(min_received_e8, 8),
            fee_decimal: format_units_decimal(fee_e8, 8),
            chainlink_reference_rate_decimal: rate_str,
            chainlink_oracle: oracle,
            expires_at_unix: now_unix.saturating_add(QUOTE_LIFETIME_SECS),
            exact_quote_sha256: String::new(),
            privacy_guarantees: vec![
                "Funds exit the shielded pool to a fresh, single-use monotonic HD ephemeral address never linked to your main EOA.".to_owned(),
                "Funding coordination and broadcast run over a dedicated isolated Tor circuit.".to_owned(),
                "Exact quote terms and Chainlink reference rate are bound via single-use SHA-256 digest.".to_owned(),
            ],
            residual_risks: vec![
                "Unshielded amount and timing are visible on-chain; prefer common pool bucket denominations.".to_owned(),
                "Cross-chain relayers (Across/CCTP) observe the destination ephemeral address and exit amount.".to_owned(),
            ],
        };
        quote.exact_quote_sha256 = compute_ai_fund_quote_sha256(&quote);
        self.pending_ai_fund_quotes.insert(quote_id, quote.clone());
        Ok(quote)
    }

    async fn private_ai_fund_execute(
        &mut self,
        req: &PrivateAIFundingExecuteRequest,
        report: &Report,
    ) -> Result<PrivateAIFundingExecuteResponse, Failure> {
        let (main_eoa, now_unix) = self.prepare_phase3_execute().await?;
        let quote = self.pending_ai_fund_quotes.get(&req.quote_id).cloned().ok_or_else(|| {
            Failure::rejected("That Private AI funding quote is missing or already consumed.", "ai missing")
        })?;

        let ephemeral = verify_ai_fund_execute(
            req,
            &quote,
            Some(main_eoa),
            &self.meta.used_ephemeral_addresses,
            &self.meta.consumed_quote_hashes,
            now_unix,
        )?;
        let (src_token_addr, src_decimals) = self.resolve_token_by_symbol_or_addr(
            &quote.source_token_symbol,
            quote.source_token_address.as_deref(),
        )?;
        let src_units = parse_decimal_to_units(&quote.source_amount_decimal, src_decimals)?;
        self.ensure_live_phase3_gate(
            "Live mainnet Private AI funding execution is preview-only and disabled in this release.",
            "ai mainnet gate",
            quote.destination_chain_id != self.network.chain_id(),
            "Cross-chain live Private AI funding requires an atomic bridge rail; refusing to unshield on the wrong chain.",
            "ai cross-chain bridge required",
            "Live-chain Private AI funding requires a gasless broadcaster/relayer rail; refusing to broadcast from your main public EOA.",
            "ai gasless rail required",
        )?;

        // Permanently consume quote, burn ephemeral index, AND persist EphemeralVaultRecord
        // BEFORE broadcasting Hop-1 unshield so a crash mid-unshield can never strand funds.
        self.pending_ai_fund_quotes.remove(&req.quote_id);
        self.meta.used_ephemeral_addresses.push(format!("{ephemeral:#x}"));
        self.meta.next_ephemeral_index = self.meta.next_ephemeral_index.max(quote.address_index.saturating_add(1));
        self.meta.consumed_quote_hashes.push(quote.exact_quote_sha256.clone());
        let vault_idx = self.push_ephemeral_vault(
            quote.address_index,
            quote.fresh_ephemeral_address.clone(),
            quote.target.clone(),
            quote.destination_chain_id,
            quote.source_token_symbol.clone(),
            quote.source_amount_decimal.clone(),
            quote.exact_quote_sha256.clone(),
            String::new(),
            quote.destination_deposit_address.clone(),
            now_unix,
            "funding_in_flight",
            Some("funding_in_flight"),
        );
        self.persist_metadata_if_saved()?;

        let (tx_hash, mode) = self
            .execute_testchain_unshield(src_token_addr, src_units, ephemeral, report)
            .await?;
        let credit_url_opt = self
            .network
            .test_chain()
            .and_then(|t| t.ai_fund_url.as_deref())
            .map(|u| format!("{}/credit", u.trim_end_matches('/')));

        self.update_vault(vault_idx, |v| {
            v.funding_tx_hash = tx_hash.clone();
            v.status = "funded".to_owned();
            v.activation_status = Some("funded_ephemeral_only".to_owned());
        });
        self.persist_metadata_if_saved()?;

        if let Some(credit_url) = credit_url_opt
            && let Err(err) = phase3_swap_ai::post_isolated_settlement_notice(
                &credit_url,
                &quote.isolated_tor_circuit_id,
                &ExternalNotifyPayload {
                    quote_id: &quote.quote_id,
                    exact_quote_sha256: &quote.exact_quote_sha256,
                    tx_hash: &tx_hash,
                    recipient: &quote.fresh_ephemeral_address,
                    isolated_tor_circuit_id: &quote.isolated_tor_circuit_id,
                },
            )
            .await
        {
            self.update_vault(vault_idx, |v| v.activation_status = Some("credit_notice_failed".to_owned()));
            let _ = self.persist_metadata_if_saved();
            return Err(err);
        }

        let (activation_tx_hash, activation_status, vault_status) = if let Some(dest_addr) =
            quote.destination_deposit_address.as_deref().and_then(hex_address)
        {
            match self
                .execute_ai_hop2_activation(quote.address_index, ephemeral, dest_addr, src_token_addr, report)
                .await
            {
                Ok(act_hash) => (Some(act_hash), "activated".to_owned(), "activated".to_owned()),
                Err(err) if matches!(err.code, Code::Network) => {
                    eprintln!(
                        "cloak-wallet: Hop-2 AI activation outcome unknown ({}): preserving order_submitted on vault #{}",
                        err.place, quote.address_index
                    );
                    (None, "order_submitted".to_owned(), "order_submitted".to_owned())
                }
                Err(err) => {
                    eprintln!(
                        "cloak-wallet: Hop-2 AI activation deferred ({}): funds remain recoverable in ephemeral vault #{}",
                        err.place, quote.address_index
                    );
                    (None, "funded_ephemeral_only".to_owned(), "funded".to_owned())
                }
            }
        } else {
            (None, "funded_ephemeral_only".to_owned(), "funded".to_owned())
        };

        if let Some(vault) = self.meta.ephemeral_vaults.get_mut(vault_idx) {
            if activation_tx_hash.is_some() {
                vault.activation_tx_hash = activation_tx_hash.clone();
            }
            if vault.status != "order_submitted" && vault.status != "activated" {
                vault.activation_status = Some(activation_status.clone());
                vault.status = vault_status;
            }
        }
        let counterparty = match &quote.destination_deposit_address {
            Some(dest) => format!("{} ({} -> {dest})", quote.target, quote.fresh_ephemeral_address),
            None => format!("{} ({})", quote.target, quote.fresh_ephemeral_address),
        };
        self.push_activity(
            "aifund",
            "privateAiFund",
            quote.source_token_symbol.clone(),
            quote.source_amount_decimal.clone(),
            quote.fee_decimal.clone(),
            now_unix,
            activation_tx_hash.clone().unwrap_or_else(|| tx_hash.clone()),
            counterparty,
            mode,
        );
        self.persist_metadata_if_saved()?;
        let _ = self.refresh(&quiet()).await;

        Ok(PrivateAIFundingExecuteResponse {
            quote_id: quote.quote_id,
            exact_quote_sha256: quote.exact_quote_sha256,
            fresh_ephemeral_address: quote.fresh_ephemeral_address,
            destination_deposit_address: quote.destination_deposit_address,
            tx_hash,
            activation_tx_hash,
            activation_status,
            status: "confirmed".to_owned(),
            submitted_at_unix: now_unix,
        })
    }

    // MARK: - Stranded-Funds-Proof Ephemeral Vault Recovery & Live Privacy Audit

    fn ephemeral_gas_thresholds(&self) -> (u128, u128) {
        if matches!(self.network, Network::Base | Network::Arbitrum | Network::Polygon) {
            (L2_EPHEMERAL_MIN_GAS_WEI, L2_ETH_DUST_RESERVE)
        } else {
            (EPHEMERAL_MIN_GAS_WEI, ETH_DUST_RESERVE)
        }
    }

    async fn ephemeral_vaults(&self) -> Result<EphemeralVaultsResponse, Failure> {
        let at = BlockId::latest();
        let (min_gas_wei, dust_reserve_wei) = self.ephemeral_gas_thresholds();
        let has_sponsor = self.network.test_chain().and_then(|t| t.ai_fund_url.as_deref()).is_some();
        let mut balances = vec![(0u128, 0u128, 0u128, false); self.meta.ephemeral_vaults.len()];
        let mut set = tokio::task::JoinSet::new();
        let (usdc_tok, weth_tok) = (self.network.usdc(), self.network.config().wrapped_base_token);
        for (i, r) in self.meta.ephemeral_vaults.iter().enumerate() {
            let should_poll = self.network.is_test() || r.destination_chain_id == self.network.chain_id()
                || r.status == "allocated_unfunded" || r.target.eq_ignore_ascii_case("darkbloom_payout");
            if should_poll && let Ok(addr) = r.ephemeral_address.parse::<Address>() {
                let rpc = self.rpc.clone();
                set.spawn(async move { (i, read_ephemeral_balances_with(&rpc, usdc_tok, weth_tok, addr, at).await) });
            }
        }
        while let Some(Ok((i, bal))) = set.join_next().await { balances[i] = bal; }
        let mut vaults = Vec::with_capacity(self.meta.ephemeral_vaults.len());
        for (i, r) in self.meta.ephemeral_vaults.iter().enumerate() {
            let should_poll = self.network.is_test() || r.destination_chain_id == self.network.chain_id()
                || r.status == "allocated_unfunded" || r.target.eq_ignore_ascii_case("darkbloom_payout");
            let (usdc, weth, eth, read_failed) = balances[i];
            let has_live_balance = usdc > 0 || weth > 0 || eth > 0;
            let (can_sweep, sweep_blocked_reason) = if !should_poll {
                (false, Some("Switch Private Funds network to inspect or sweep this vault.".to_owned()))
            } else if read_failed {
                (false, Some("Balance read failed over RPC — refresh before sweeping.".to_owned()))
            } else if !self.network.has_railgun_pool() {
                if usdc > 0 {
                    if eth >= min_gas_wei { (true, None) }
                    else { (false, Some("Needs ~0.00015 Base ETH on this staging address for L2 gas to approve & shield USDC.".to_owned())) }
                } else if eth > dust_reserve_wei { (true, None) }
                else if weth > 0 { (false, Some("WETH cannot be swept directly into Base Privacy Pools v2.".to_owned())) }
                else { (false, None) }
            } else if usdc > 0 || weth > 0 {
                if eth >= min_gas_wei || has_sponsor { (true, None) }
                else { (false, Some("Needs ETH gas on this ephemeral address to shield ERC-20 tokens.".to_owned())) }
            } else if eth > dust_reserve_wei { (true, None) }
            else { (false, None) };
            let swept_eth_floor = if has_sponsor { 20_000_000_000_000_000 } else { dust_reserve_wei };
            let effective_status = if (r.status == "allocated_unfunded" && has_live_balance)
                || (r.status == "swept" && (usdc > 0 || weth > 0 || eth > swept_eth_floor))
            {
                "funded".to_owned()
            } else {
                r.status.clone()
            };
            vaults.push(EphemeralVaultStatus {
                address_index: r.address_index,
                ephemeral_address: r.ephemeral_address.clone(),
                target: r.target.clone(),
                destination_chain_id: r.destination_chain_id,
                token_symbol: r.token_symbol.clone(),
                funded_amount_decimal: r.funded_amount_decimal.clone(),
                live_usdc_decimal: format_units_decimal(usdc, 6),
                live_eth_decimal: format_units_decimal(eth, 18),
                live_weth_decimal: (weth > 0).then(|| format_units_decimal(weth, 18)),
                polled_chain_id: should_poll.then_some(self.network.chain_id()),
                balance_read_failed: read_failed,
                can_sweep_on_active_network: Some(can_sweep),
                sweep_blocked_reason,
                funding_tx_hash: r.funding_tx_hash.clone(),
                destination_deposit_address: r.destination_deposit_address.clone(),
                activation_tx_hash: r.activation_tx_hash.clone(),
                activation_status: r.activation_status.clone(),
                created_at_unix: r.created_at_unix,
                status: effective_status,
                sweep_tx_hash: r.sweep_tx_hash.clone(),
            });
        }
        Ok(EphemeralVaultsResponse { vaults })
    }

    /// Sweeps any leftover ERC-20 / ETH balance from a one-time Private AI ephemeral HD address
    /// STRICTLY back into this wallet's RAILGUN `0zk` shielded pool — NEVER to the main EOA.
    async fn sweep_ephemeral(
        &mut self,
        address_index: u32,
        report: &Report,
    ) -> Result<SweepEphemeralResponse, Failure> {
        let main_eoa = self.sender()?.address();
        let ephemeral_signer = self
            .keys
            .derive_ephemeral_signer(address_index)
            .ok_or_else(|| Failure::internal("ephemeral sweep hd"))?;
        let ephemeral_addr = ephemeral_signer.address();
        Failure::reject_if(
            ephemeral_addr == main_eoa,
            "Refused sweep: derived address collides with main public EOA.",
            "sweep eoa collision",
        )?;

        self.rpc.check_chain(self.network.chain_id()).await?;
        let (usdc, weth, at) = (self.network.usdc(), self.network.config().wrapped_base_token, BlockId::latest());
        let usdc_units: u128 = self
            .rpc
            .read_required(usdc, Erc20::balanceOfCall { owner: ephemeral_addr }, at)
            .await?
            .try_into()
            .unwrap_or(0);
        let weth_units = self.erc20_u128_checked(weth, ephemeral_addr, at).await.unwrap_or(0);
        let eth_units: u128 = self.rpc.eth_balance(ephemeral_addr, at).await?.try_into().unwrap_or(0);

        let (min_gas_wei, dust_reserve_wei) = self.ephemeral_gas_thresholds();
        let (swept_token_symbol, swept_amount_decimal, tx_hash, destination_protocol, settlement_status, sponsored_sweep_gas) = if !self.network.has_railgun_pool() {
            let main_signer = self.sender()?.clone();
            let (sym, amount_units) = if usdc_units > 0 {
                if eth_units < min_gas_wei { return Err(Failure::new(Code::InsufficientFunds, "This Base ephemeral address holds USDC but needs ~0.00015 Base ETH for L2 gas to approve and shield into Privacy Pools v2. Cloak refuses to pay gas from your main wallet (that would link them). Withdraw a tiny amount of Base ETH to this same address from Darkbloom or an unrelated source, then retry.", "sweep ppv2 gas")); }
                ("USDC", usdc_units)
            } else if eth_units > dust_reserve_wei { ("ETH", eth_units.saturating_sub(dust_reserve_wei)) }
            else { return Err(Failure::new(Code::InsufficientFunds, "No recoverable balance remains on that ephemeral address.", "sweep empty")); };
            let pp = self.pp_live.as_mut().ok_or_else(|| Failure::rejected("Privacy Pools v2 session is unavailable on this network.", "sweep ppv2 unavailable"))?;
            let (tx_hash, display_amt, pp_status) = pp.deposit_from_funding_signer(sym, amount_units, &main_signer, &ephemeral_signer, report).await?;
            (sym.to_owned(), display_amt, tx_hash, "privacy_pools_v2".to_owned(), pp_status, false)
        } else {
            Failure::reject_if(
                !crate::real_rails::execution_allowed_on_chain(self.network.chain_id()),
                concat!(
                    "Mainnet RAILGUN sweep execution is locked pending external audit sign-off. ",
                    "Switch to Privacy Pools v2 on Base/Ethereum or use Sepolia."
                ),
                "railgun mainnet lock",
            )?;
            let (mut sponsored, gas_msg) = (false, "That ephemeral address holds ERC-20 tokens but needs ETH for gas to re-shield into 0zk. Cloak refuses to fund gas from your main wallet (that would link them).");
            let erc20_pick = (usdc_units > 0)
                .then_some(("USDC", usdc, usdc_units, 6u8))
                .or_else(|| (weth_units > 0).then_some(("WETH", weth, weth_units, 18u8)));
            let (sym, amt, txs) = if let Some((label, tok, units, dec)) = erc20_pick {
                sponsored = self.sponsor_ephemeral_gas_if_needed(ephemeral_addr, eth_units, gas_msg, "sweep gas").await?;
                (label.to_owned(), format_units_decimal(units, dec), self.deposit_transactions(Some(tok), units, ephemeral_addr).await?)
            } else if eth_units > dust_reserve_wei {
                let sweepable = eth_units.saturating_sub(dust_reserve_wei);
                ("ETH".to_owned(), format_units_decimal(sweepable, 18), self.deposit_transactions(None, sweepable, ephemeral_addr).await?)
            } else { return Err(Failure::new(Code::InsufficientFunds, "No recoverable balance remains on that ephemeral address.", "sweep empty")); };
            let hashes = self.simulate_price_and_submit(&ephemeral_signer, txs, 21_000, report).await?;
            (sym, amt, hashes.last().map(ToString::to_string).unwrap_or_default(), "railgun".to_owned(), "confirmed".to_owned(), sponsored)
        };
        let (now_unix, (rem_usdc, rem_weth, rem_eth, rem_read_failed)) = (unix_now() as i64, self.read_ephemeral_balances(ephemeral_addr, at).await);
        let settlement_confirmed = matches!(settlement_status.as_str(), "confirmed" | "confirmed_on_chain" | "asp_screening_pending");
        let eth_cleared = rem_eth <= dust_reserve_wei || (sponsored_sweep_gas && eth_units <= dust_reserve_wei);
        let new_status = if settlement_confirmed && !rem_read_failed && rem_usdc == 0 && rem_weth == 0 && eth_cleared { "swept" } else { "funded" };
        if let Some(rec) = self.meta.ephemeral_vaults.iter_mut().find(|v| v.address_index == address_index) { rec.status = new_status.to_owned(); rec.sweep_tx_hash = Some(tx_hash.clone()); }
        let (ephem_checksum, pool_label) = (ephemeral_addr.to_checksum(None), if destination_protocol == "privacy_pools_v2" { "Privacy Pools v2" } else { "shielded 0zk pool" });
        self.push_activity("sweep", "shield", swept_token_symbol.clone(), swept_amount_decimal.clone(), "0".to_owned(), now_unix, tx_hash.clone(), format!("Sweep ephemeral #{address_index} ({ephem_checksum}) -> {pool_label} ({settlement_status})"), BroadcastMode::SelfEoa);
        self.persist_metadata_if_saved()?;
        let _ = self.refresh(&quiet()).await;
        Ok(SweepEphemeralResponse { address_index, ephemeral_address: ephem_checksum, swept_token_symbol, swept_amount_decimal, destination_private_address: self.keys.railgun.address().to_string(), destination_protocol: Some(destination_protocol), tx_hash, status: new_status.to_owned(), settlement_status: Some(settlement_status) })
    }

    async fn privacy_audit(&self) -> Result<PrivacyAuditReport, Failure> {
        let now_unix = unix_now() as i64;
        let (state_v2, perms_octal, opaque_ok) = self.state.audit_storage();
        let (artifacts_verified, artifacts_total, tampered_paths) = self.artifacts.verify_all_cached();
        let rpc_quorum_count = self.rpc.endpoint_count();
        let rpc_quorum_agreed = self.rpc.block_number().await.is_ok();

        let has_usdc_feed = self.network.oracle_feeds().usdc_usd.is_some();
        let (chainlink_live, eth_usd_price, usdc_usd_price, oracle_age_seconds) =
            match self.read_chainlink_feeds().await {
                Ok((eth, usdc, block_ts)) => {
                    let eth_age = block_ts.saturating_sub(eth.updated_at as i64).max(0);
                    let worst_age = if has_usdc_feed {
                        eth_age.max(block_ts.saturating_sub(usdc.updated_at as i64).max(0))
                    } else {
                        eth_age
                    };
                    (
                        true,
                        Some(format_units_decimal(eth.answer.try_into().unwrap_or(0), eth.decimals)),
                        has_usdc_feed.then(|| format_units_decimal(usdc.answer.try_into().unwrap_or(0), usdc.decimals)),
                        Some(worst_age),
                    )
                }
                Err(_) => (false, None, None, None),
            };

        let mut seen = BTreeSet::new();
        let mut reuse_count = 0usize;
        let mut eoa_collision_count = 0usize;
        let main_lower = self.keys.public.as_ref().map(|s| format!("{:#x}", s.address()));
        for addr in &self.meta.used_ephemeral_addresses {
            let norm = addr.to_ascii_lowercase();
            if !seen.insert(norm.clone()) {
                reuse_count += 1;
            }
            if main_lower.as_deref() == Some(norm.as_str()) {
                eoa_collision_count += 1;
            }
        }

        let sync_cache_status = self.sync_cache.status(self.network.chain_id());

        let poi_posture = self.network.poi_posture();
        let poi_synced = match poi_posture {
            "privacy-pools-asp-only" => Some(self.pp_live.as_ref().is_some_and(|pp| {
                let s = pp.live_state();
                s.verifier_codehash_verified && s.synced_block > 0 && s.asp_leaf_count > 0
            })),
            "local-merkle-poi" => Some(self.poi_synced && self.railgun.synced_block() > 0 && rpc_quorum_agreed),
            _ => None,
        };

        Ok(PrivacyAuditReport {
            chain_id: self.network.chain_id(),
            audited_at_unix: now_unix,
            state_file_encrypted_v2: state_v2,
            state_permissions_octal: perms_octal,
            opaque_state_filename: opaque_ok,
            artifacts_verified_count: artifacts_verified,
            artifacts_total_pinned: artifacts_total,
            tampered_artifact_paths: tampered_paths,
            rpc_quorum_count,
            rpc_quorum_agreed,
            chainlink_live,
            eth_usd_price,
            usdc_usd_price,
            oracle_age_seconds,
            poi_posture: poi_posture.to_owned(),
            poi_synced,
            tls_resumption_disabled: true,
            ephemeral_vault_count: self.meta.ephemeral_vaults.len(),
            ephemeral_reuse_count: reuse_count,
            main_eoa_collision_count: eoa_collision_count,
            consumed_quote_count: self.meta.consumed_quote_hashes.len(),
            crypto_posture: Some(crate::lean_pcs::CryptoPostureDto::railgun_classical_baseline()),
            network_privacy_inventory: Some(
                crate::lean_pcs::NetworkPrivacyInventoryDto::default_cloak_inventory(),
            ),
            sync_cache_installed: Some(sync_cache_status.installed),
            sync_cache_finalized_block: sync_cache_status.finalized_block_number,
            eip7702_collision_guard_enabled: Some(true),
            raw_tail_calls_blocked: Some(true),
            bn254_advisory: Some(crate::typed_intents::bn254_advisory()),
        })
    }

    async fn install_sync_cache(
        &self,
        req: &crate::sync_cache::InstallSyncCacheRequest,
    ) -> Result<crate::sync_cache::SyncCacheStatusReply, Failure> {
        Failure::reject_if(
            !self.network.is_test() && req.test_pinned_keys.is_some(),
            "Custom sync-cache signing keys are forbidden on live networks.",
            "sync_cache live_custom_key_forbidden",
        )?;
        let pinned = match &req.test_pinned_keys {
            Some(k) => k.decode()?,
            None => crate::sync_cache::live_pinned_snapshot_keys().ok_or_else(|| {
                Failure::rejected(
                    "Official Cloak dual-signed sync-cache release keys are not yet provisioned for live networks.",
                    "sync_cache release_keys_unprovisioned",
                )
            })?,
        };
        let chain_id = self.network.chain_id();
        let (manifest, finalized_hash) =
            crate::sync_cache::verify_dual_signed_manifest(&req.bundle, &pinned, chain_id)?;
        crate::sync_cache::verify_manifest_quorum_anchor(&self.rpc, &manifest, finalized_hash)
            .await?;
        for file in &manifest.files {
            if let Some(hex_body) = req.objects_hex.get(&file.path) {
                let raw_bytes = hex::decode(hex_body.trim().strip_prefix("0x").unwrap_or(hex_body.trim()))
                    .map_err(|_| {
                        Failure::invalid_request(
                            "Sync-cache object payload must be valid hex.",
                            "sync_cache object_hex",
                        )
                    })?;
                self.sync_cache.install_object(file, &raw_bytes)?;
            }
        }
        self.sync_cache
            .activate_verified_manifest(&manifest, &req.bundle.manifest_json)?;
        Ok(self.sync_cache.status(chain_id))
    }

    fn stealth_address(&self) -> Result<crate::stealth::StealthAddressReply, Failure> {
        let chain_id = self.network.chain_id();
        let stealth_keys = self.keys.stealth_keys()?;
        let prefix = match chain_id {
            1 => "eth",
            42_161 => "arb",
            137 => "matic",
            8_453 => "base",
            11_155_111 => "sep",
            _ => "dev",
        };
        let start_block = self
            .meta
            .stealth_start_block
            .unwrap_or_else(|| crate::stealth::announcer_deploy_block(chain_id));
        Ok(crate::stealth::StealthAddressReply {
            schema_version: "cloak-wallet/v1".to_owned(),
            chain_id,
            scheme_id: crate::stealth::ERC5564_SCHEME_ID,
            stealth_meta_address_uri: stealth_keys.meta_address.to_uri(prefix),
            spending_pubkey_hex: format!("0x{}", hex::encode(stealth_keys.meta_address.spending_pubkey)),
            viewing_pubkey_hex: format!("0x{}", hex::encode(stealth_keys.meta_address.viewing_pubkey)),
            stealth_start_block: start_block,
            announcer_address: crate::stealth::ERC5564_ANNOUNCER_ADDRESS.to_checksum(None),
            registry_address: crate::stealth::ERC6538_REGISTRY_ADDRESS.to_checksum(None),
            register_keys_calldata_hex: format!(
                "0x{}",
                hex::encode(stealth_keys.register_keys_calldata())
            ),
            atomic_announce_enforced: true,
        })
    }

    async fn resolve_ens(
        &self,
        req: &crate::stealth::ResolveEnsRequest,
    ) -> Result<crate::stealth::ResolvedEnsRecord, Failure> {
        let registry_override = match &req.ens_registry_override {
            Some(raw) if self.network.is_test() => Some(hex_address(raw).ok_or_else(|| {
                Failure::invalid_request("Invalid ENS registry override address.", "ens registry")
            })?),
            Some(_) => {
                return Err(Failure::rejected(
                    "ENS registry override is forbidden on live networks.",
                    "ens live_registry_override_forbidden",
                ));
            }
            None => None,
        };
        if !self.network.is_test() && !crate::http::has_active_proxy() {
            return Err(Failure::rejected(
                "ENS lookup requires an active Tor proxy on live networks.",
                "ens tor_required",
            ));
        }
        if matches!(self.network, Network::Ethereum | Network::Sepolia | Network::Test(_)) {
            return crate::stealth::resolve_ens_over_tor(&self.rpc, &req.name, registry_override).await;
        }
        let mainnet_url = Url::parse("https://ethereum-rpc.publicnode.com")
            .map_err(|_| Failure::internal("ens mainnet url"))?;
        let ens_rpc = QuorumRpc::new(&[mainnet_url])?;
        crate::stealth::resolve_ens_over_tor(&ens_rpc, &req.name, registry_override).await
    }

    fn prepare_typed_intent(
        &self,
        req: &crate::typed_intents::PrepareTypedIntentRequest,
    ) -> Result<crate::typed_intents::TypedIntentDryRunV1, Failure> {
        let sender = self
            .keys
            .public
            .as_ref()
            .map(PrivateKeySigner::address)
            .unwrap_or(Address::ZERO);
        crate::typed_intents::prepare_typed_intent_dry_run(self.network.chain_id(), sender, req)
    }

    fn resolve_net_sell_units(
        &self,
        symbol: &str,
        addr_opt: Option<&str>,
        amount_decimal: &str,
    ) -> Result<(Address, u8, u128, u128), Failure> {
        let (addr, dec) = self.resolve_token_by_symbol_or_addr(symbol, addr_opt)?;
        let sell_units = parse_decimal_to_units(amount_decimal, dec)?;
        let railgun_fee = sell_units.saturating_mul(25) / 10_000;
        let net_sell = sell_units.saturating_sub(railgun_fee);
        Ok((addr, dec, railgun_fee, net_sell))
    }

    fn resolve_token_by_symbol_or_addr(
        &self,
        symbol: &str,
        addr_opt: Option<&str>,
    ) -> Result<(Address, u8), Failure> {
        if let Some(addr) = addr_opt.and_then(hex_address) {
            let dec = self.known_token_meta(addr).map_or(6, |(_, d)| d);
            return Ok((addr, dec));
        }
        match phase3_swap_ai::normalize_token_sym(symbol) {
            "USDC" => Ok((self.network.usdc(), 6)),
            "ETH" => Ok((self.network.config().wrapped_base_token, 18)),
            _ => Err(Failure::invalid_request(
                "Unsupported token symbol for shielded execution.",
                "token resolve",
            )),
        }
    }

    async fn execute_testchain_unshield(
        &mut self,
        token: Address,
        amount_units: u128,
        recipient: Address,
        report: &Report,
    ) -> Result<(String, BroadcastMode), Failure> {
        let dest = Destination::Public(recipient);
        let test_broadcaster = self.network.test_chain().and_then(|tc| {
            Some((tc.broadcaster_url.as_ref()?.clone(), tc.broadcaster_address.as_ref()?.clone()))
        });

        if let Some((b_url, b_addr)) = test_broadcaster && token == self.network.usdc() {
            let fee_units = 200_000u128;
            let fee_output = FeeOutput {
                to: private_address(&b_addr, self.network.chain_id())?,
                token,
                amount: fee_units,
            };
            let (proved, _, nullifiers) = self
                .prove_spend_guarded(token, amount_units, &dest, Some(&fee_output), None, None, &[], report)
                .await?;
            let sim_res = self.neutral_simulate(&proved.tx_data).await;
            self.discard_on_err(&proved.proved_operations, sim_res).await?;
            report(Progress::Step { step: Step::Sending });
            let spec = BroadcasterSpec {
                url: b_url,
                railgun_address: b_addr,
                fee_token: token.to_checksum(None),
                fee_amount: fee_units.to_string(),
                max_fee_cap: "250000".to_owned(),
                fallback_broadcasters: Vec::new(),
            };
            let submit_res = self.submit_broadcaster(&spec, &proved.tx_data, &nullifiers).await;
            let tx_hash = self.discard_on_err(&proved.proved_operations, submit_res).await?;
            report(Progress::Step { step: Step::Confirming });
            let confirmed = match broadcast::confirm_by_hash(self.rpc.primary(), tx_hash).await {
                Ok(h) => h,
                Err(err) => {
                    if matches!(err.code, Code::Reverted) {
                        self.railgun.discard(&proved.proved_operations).await;
                    }
                    return Err(err);
                }
            };
            return Ok((confirmed.to_string(), BroadcastMode::PublicBroadcaster));
        }

        Failure::reject_if(
            !self.network.is_test(),
            "Refusing to fall back to main public EOA broadcast on a live network.",
            "live self-eoa blocked",
        )?;

        let signer = self.sender()?;
        let (proved, _, _) = self
            .prove_spend_guarded(token, amount_units, &dest, None, None, None, &[], report)
            .await?;
        let outcome = self.submit(&signer, vec![proved.tx_data.from(signer.address())], report).await;
        if let Err(ref err) = outcome && matches!(err.code, Code::Rejected | Code::Reverted) {
            self.railgun.discard(&proved.proved_operations).await;
        }
        Ok((outcome?.first().map(ToString::to_string).unwrap_or_default(), BroadcastMode::SelfEoa))
    }

    async fn execute_ai_hop2_activation(
        &self,
        address_index: u32,
        ephemeral_addr: Address,
        destination_addr: Address,
        token_addr: Address,
        report: &Report,
    ) -> Result<String, Failure> {
        let ephemeral_signer = self
            .keys
            .derive_ephemeral_signer(address_index)
            .ok_or_else(|| Failure::internal("hop2 ephemeral hd"))?;
        if ephemeral_signer.address() != ephemeral_addr {
            return Err(Failure::internal("hop2 signer mismatch"));
        }
        let at = BlockId::latest();
        let token_bal = self
            .rpc
            .read_required(token_addr, Erc20::balanceOfCall { owner: ephemeral_addr }, at)
            .await?;
        let eth_bal = self.rpc.eth_balance(ephemeral_addr, at).await?;

        let hop2_tx = if !token_bal.is_zero() {
            self.sponsor_ephemeral_gas_if_needed(
                ephemeral_addr,
                eth_bal.try_into().unwrap_or(u128::MAX),
                "Ephemeral hop address needs ETH gas for Hop 2 activation.",
                "hop2 gas",
            )
            .await?;
            real_rails::build_ai_rail_activation_tx(ephemeral_addr, destination_addr, Some(token_addr), token_bal)
        } else if eth_bal > U256::from(2_000_000_000_000_000u128) {
            let send_eth = eth_bal.saturating_sub(U256::from(2_000_000_000_000_000u128));
            real_rails::build_ai_rail_activation_tx(ephemeral_addr, destination_addr, None, send_eth)
        } else {
            return Err(Failure::new(
                Code::InsufficientFunds,
                "No arrived balance found on ephemeral hop address.",
                "hop2 empty",
            ));
        };
        let hashes = self.simulate_price_and_submit(&ephemeral_signer, vec![hop2_tx], 21_000, report).await?;
        Ok(hashes.last().map(ToString::to_string).unwrap_or_default())
    }

    async fn sync_to(&mut self, target: u64, report: &Report) -> Result<(), Failure> {
        if !self.network.has_railgun_pool() {
            self.railgun.sync_history_to(target).await?;
            report(Progress::Sync { block: target, target });
            return Ok(());
        }
        let mut cursor = self.railgun.synced_block();
        let deployment_block = self.network.config().deployment_block;
        let step = sync_step_blocks(&self.network);
        let mut last_saved_block = cursor;
        let mut last_saved_at: Option<std::time::Instant> = None;
        report(Progress::Sync {
            block: cursor.max(deployment_block.saturating_sub(1)).min(target),
            target,
        });
        while cursor < target {
            let next = next_sync_cursor(cursor, deployment_block, step, target);
            let display_block = cursor.max(deployment_block.saturating_sub(1)).min(target);
            if let Err(err) = beating(
                self.railgun.sync_history_to(next),
                report,
                Progress::Sync { block: display_block, target },
            )
            .await
            {
                if self.railgun.synced_block() > last_saved_block {
                    self.save_checkpoint_progress();
                }
                return Err(err);
            }
            let actual_synced = self.railgun.synced_block();
            cursor = actual_synced.max(next);
            report(Progress::Sync { block: cursor, target });
            if actual_synced > last_saved_block
                && (!self.network.is_test() || last_saved_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)))
            {
                self.save_checkpoint_progress();
                last_saved_block = actual_synced;
                last_saved_at = Some(std::time::Instant::now());
            }
        }
        let synced_block = self.railgun.synced_block();
        if synced_block > last_saved_block {
            self.save_checkpoint_progress();
        }
        self.poi_synced = false;
        beating(self.railgun.refresh_proofs(), report, Progress::Sync { block: synced_block, target }).await?;
        self.poi_synced = true;
        Ok(())
    }

    async fn snapshot(&mut self, block: u64, read_block: u64) -> Result<Snapshot, Failure> {
        let at = BlockId::number(read_block.max(block));
        let usdc = self.network.usdc();
        let usdc_details = self.usdc_token(at).await?;
        let mut held = self.private_balances().await;
        let (usdc_available, usdc_pending) = held.remove(&usdc).unwrap_or_default();
        let mut private = vec![private_row(usdc, usdc_details.clone(), usdc_available, usdc_pending)];
        for (token, (available, pending)) in held {
            if available.is_zero() && pending.is_zero() {
                continue;
            }
            if let Some(details) = self.token(token, at).await? {
                private.push(private_row(token, details, available, pending));
            }
        }

        let public = match &self.keys.public {
            Some(signer) => {
                let owner = signer.address();
                let eth = self.rpc.eth_balance(owner, at).await?;
                let usdc_public = self.rpc.read_required(usdc, Erc20::balanceOfCall { owner }, at).await?;
                vec![
                    PublicBalance { token: None, symbol: "ETH".to_owned(), decimals: 18, amount: eth.to_string() },
                    PublicBalance {
                        token: Some(usdc.to_checksum(None)),
                        symbol: usdc_details.symbol,
                        decimals: usdc_details.decimals,
                        amount: usdc_public.to_string(),
                    },
                ]
            }
            None => Vec::new(),
        };
        Ok(Snapshot { block, private, public })
    }

    async fn private_balances(&mut self) -> BTreeMap<Address, (U256, U256)> {
        self.private_balances_excluding(None).await
    }

    async fn private_balances_excluding(&mut self, exclude_key: Option<&str>) -> BTreeMap<Address, (U256, U256)> {
        let mut held: BTreeMap<Address, (U256, U256)> = BTreeMap::new();
        for entry in self.railgun.balances(self.keys.railgun.address()).await {
            let AssetId::Erc20(token) = entry.asset else { continue };
            let (available, pending) = held.entry(token).or_default();
            match entry.poi_status {
                None | Some(PoiStatus::Valid) => *available += U256::from(entry.amount),
                Some(_) => *pending += U256::from(entry.amount),
            }
        }
        apply_inflight_spend_locks(&mut held, &self.meta.recovery_rows, self.network.config().wrapped_base_token, exclude_key);
        held
    }

    async fn token(&mut self, address: Address, at: BlockId) -> Result<Option<Token>, Failure> {
        if let Some(token) = self.meta.tokens.get(&address) {
            return Ok(Some(token.clone()));
        }
        let symbol = chain::read(self.rpc.primary(), address, Erc20::symbolCall {}, at).await?;
        let decimals = chain::read(self.rpc.primary(), address, Erc20::decimalsCall {}, at).await?;
        let (Some(symbol), Some(decimals)) = (symbol, decimals) else { return Ok(None) };
        let token = Token { symbol, decimals };
        self.meta.tokens.insert(address, token.clone());
        Ok(Some(token))
    }

    async fn usdc_token(&mut self, at: BlockId) -> Result<Token, Failure> {
        self.token(self.network.usdc(), at)
            .await?
            .ok_or_else(|| Failure::new(Code::Network, "The network gave a wrong answer.", "usdc"))
    }

    async fn symbol(&mut self, token: Address) -> Result<String, Failure> {
        self.token(token, BlockId::latest())
            .await?
            .map(|t| t.symbol)
            .ok_or_else(|| Failure::invalid_request("That token is not valid.", "token"))
    }

    async fn check_funds(
        &mut self,
        chosen: &Move,
        owner: Address,
        fee_output: Option<&FeeOutput>,
        exclude_recovery_key: Option<&str>,
    ) -> Result<(), Failure> {
        match chosen {
            Move::Deposit { token: None, amount } => {
                if chain::eth_balance(self.rpc.primary(), owner, BlockId::latest()).await? < U256::from(*amount) {
                    return Err(short("Not enough ETH in the public wallet."));
                }
            }
            Move::Deposit { token: Some(token), amount } => {
                let symbol = self.symbol(*token).await?;
                let held = chain::read_required(
                    self.rpc.primary(),
                    *token,
                    Erc20::balanceOfCall { owner },
                    BlockId::latest(),
                )
                .await?;
                if held < U256::from(*amount) {
                    return Err(short(format!("Not enough {symbol} in the public wallet.")));
                }
            }
            Move::Spend { token, amount, .. } => {
                let symbol = self.symbol(*token).await?;
                let (available, pending) = self.private_balances_excluding(exclude_recovery_key).await.remove(token).unwrap_or_default();
                let needed = U256::from(*amount) + U256::from(fee_output.map_or(0u128, |f| f.amount));
                if available < needed {
                    return Err(short(if available + pending >= needed {
                        format!("Part of your private {symbol} is not spendable yet.")
                    } else {
                        format!("Not enough {symbol} in the private wallet.")
                    }));
                }
            }
        }
        Ok(())
    }

    async fn check_network_fee(&self, chosen: &Move, owner: Address, network_fee: U256) -> Result<(), Failure> {
        let eth = chain::eth_balance(self.rpc.primary(), owner, BlockId::latest()).await?;
        match chosen {
            Move::Deposit { token: None, amount } if eth < U256::from(*amount) + network_fee => {
                Err(short("Leave some ETH for the network fee."))
            }
            _ if eth < network_fee => Err(short("Not enough ETH in the public wallet to pay the network fee.")),
            _ => Ok(()),
        }
    }

    async fn protocol_fee(&self, chosen: &Move) -> Result<u128, Failure> {
        let pool = self.network.config().railgun_smart_wallet;
        let at = if self.rpc.quorum_active() {
            BlockId::number(self.rpc.block_number().await?)
        } else {
            BlockId::latest()
        };
        let bps = match chosen {
            Move::Deposit { .. } => self.rpc.read_required(pool, RailgunPool::shieldFeeCall {}, at).await?,
            Move::Spend { to: Destination::Public(_), .. } => {
                self.rpc.read_required(pool, RailgunPool::unshieldFeeCall {}, at).await?
            }
            Move::Spend { to: Destination::Private(_), .. } => return Ok(0),
        };
        let bps_u256 = U256::from(bps);
        if bps_u256 > U256::from(10_000u64) {
            return Err(Failure::rejected("Protocol fee rate exceeded 100%.", "protocol fee bps"));
        }
        Ok(action::protocol_fee(chosen.amount(), bps_u256))
    }

    async fn deposit_transactions(
        &self,
        token: Option<Address>,
        amount: u128,
        owner: Address,
    ) -> Result<Vec<TransactionRequest>, Failure> {
        let recipient = self.keys.railgun.address();
        let (mut txs, shield) = match token {
            None => (Vec::new(), self.railgun.shield()?.shield_native(recipient, amount)),
            Some(token) => {
                let pool = self.network.config().railgun_smart_wallet;
                let allowance = chain::read_required(
                    self.rpc.primary(),
                    token,
                    Erc20::allowanceCall { owner, spender: pool },
                    BlockId::latest(),
                )
                .await?;
                let approval = (allowance < U256::from(amount)).then(|| chain::approve(token, pool, amount));
                let shield = self.railgun.shield()?.shield(recipient, AssetId::Erc20(token), amount);
                (approval.into_iter().collect(), shield)
            }
        };
        txs.extend(shield.build(&mut rand::rng()).map_err(|_| Failure::internal("shield"))?);
        Ok(txs.into_iter().map(|tx| tx.from(owner)).collect())
    }

    async fn spends(
        &mut self,
        token: Address,
        amount: u128,
        to: &Destination,
        fee: Option<&FeeOutput>,
        adapt: Option<(Address, [u8; 32])>,
    ) -> Result<Vec<Spend>, Failure> {
        self.railgun
            .spends(self.keys.railgun.clone(), token, amount, to, fee, adapt, &mut rand::rng())
            .await
    }

    async fn submit(
        &self,
        signer: &PrivateKeySigner,
        transactions: Vec<TransactionRequest>,
        report: &Report,
    ) -> Result<Vec<B256>, Failure> {
        chain::simulate(self.rpc.primary(), transactions.clone()).await?;
        report(Progress::Step { step: Step::Sending });
        let pending = chain::broadcast(self.rpc.primary(), signer, self.network.chain_id(), transactions).await?;
        report(Progress::Step { step: Step::Confirming });
        chain::confirm(pending).await
    }

    fn privacy_pools_state(&self, refs: &[String]) -> crate::privacy_pools_live::PrivacyPoolsLiveState {
        match &self.pp_live {
            Some(pp) => pp.live_state_for(refs),
            None => crate::privacy_pools_live::unsupported_chain_state(
                self.network.chain_id(),
                match self.network.chain_id() {
                    42_161 => "arbitrum",
                    137 => "polygon",
                    31_337 => "testchain",
                    _ => "unsupported",
                },
            ),
        }
    }

    fn pp_live_mut(&mut self) -> Result<&mut crate::privacy_pools_live::PrivacyPoolsLiveSession, Failure> {
        self.pp_live.as_mut().ok_or_else(|| {
            Failure::rejected("Switch to Base, Ethereum, or Sepolia for Privacy Pools v2.", "pp unsupported_chain")
        })
    }

    async fn privacy_pools_sync(&mut self, rescan_notes: bool) -> Result<crate::privacy_pools_live::PrivacyPoolsLiveState, Failure> {
        let signer = self.sender()?;
        let mut live = self.pp_live_mut()?.sync_with_options(&signer, rescan_notes).await?;
        if live.synced_block > 0 {
            live.pool_stats = self.refresh_ppv2_stats(Some(live.synced_block), unix_now() as i64).await;
        }
        self.sync_ephemeral_vaults_from_pp();
        Ok(live)
    }

    async fn privacy_pools_execute(
        &mut self,
        req: &crate::privacy_pools_live::PrivacyPoolsExecuteRequest,
        report: &Report,
    ) -> Result<crate::privacy_pools_live::PrivacyPoolsExecutedReply, Failure> {
        let signer = self.sender()?;
        let rpc = self.rpc.clone();
        let pp = self.pp_live_mut()?;
        let wd_info = pp.prepared_withdraw_info(&req.op_id);
        let reply = pp.execute(req, &signer, &rpc, report).await?;
        if let Some((rcpt, sym, amt)) = wd_info
            && let Some(v) = self.meta.ephemeral_vaults.iter_mut().find(|v| v.status == "allocated_unfunded" && v.ephemeral_address.eq_ignore_ascii_case(&rcpt))
        {
            let update = match reply.status.as_str() {
                "confirmed_on_chain" => Some(("funded", Some("funded_ephemeral_only"))),
                "in_flight_submitted" | "asp_screening_pending" => {
                    Some(("funding_in_flight", None))
                }
                _ => None, // Reverted/failed withdrawal must keep ephemeral vault allocated_unfunded.
            };
            if let Some((status, act_status)) = update {
                v.status = status.to_owned();
                v.activation_status = act_status.map(str::to_owned);
                v.token_symbol = sym;
                v.funded_amount_decimal = amt;
                v.funding_tx_hash = reply.tx_hash.clone();
                let _ = self.persist_metadata_if_saved();
            }
        }
        Ok(reply)
    }
    async fn privacy_pools_reconcile(
        &mut self,
        op_id: Option<&str>,
    ) -> Result<crate::privacy_pools_live::PrivacyPoolsLiveState, Failure> {
        let signer = self.sender()?;
        let state = self.pp_live_mut()?.reconcile(op_id, &signer).await?;
        self.sync_ephemeral_vaults_from_pp();
        Ok(state)
    }

    fn sync_ephemeral_vaults_from_pp(&mut self) {
        let Some(pp) = self.pp_live.as_ref() else { return; };
        let mut changed = false;
        for v in &mut self.meta.ephemeral_vaults {
            if v.status != "funding_in_flight" || v.funding_tx_hash.is_empty() { continue; }
            match pp.recovery_row_outcome_by_tx(&v.funding_tx_hash) {
                Some("confirmed_on_chain") => {
                    v.status = "funded".to_owned();
                    v.activation_status = Some("funded_ephemeral_only".to_owned());
                    changed = true;
                }
                Some("reverted_on_chain" | "dropped_on_chain" | "expired_not_spent") => {
                    v.status = "allocated_unfunded".to_owned();
                    v.activation_status = None;
                    v.funding_tx_hash.clear();
                    changed = true;
                }
                _ => {}
            }
        }
        if changed { let _ = self.persist_metadata_if_saved(); }
    }
}

fn tx_target_or(tx: &TransactionRequest, fallback: Address) -> Address {
    tx.to.and_then(|k| k.to().copied()).unwrap_or(fallback)
}

fn resolve_destination_chain_token(
    destination_chain_id: u64,
    symbol: &str,
    explicit_addr: Option<&str>,
) -> Result<(Address, u8), Failure> {
    if let Some(pair) = real_rails::canonical_token_address(destination_chain_id, symbol) {
        return Ok(pair);
    }
    if let Some(addr) = explicit_addr.and_then(hex_address) {
        let dec = match symbol.trim().to_ascii_uppercase().as_str() {
            "USDC" | "USDC.E" | "USDT" => 6,
            _ => 18,
        };
        return Ok((addr, dec));
    }
    Err(Failure::invalid_request(
        "Unsupported destination chain or token for cross-chain bridge.",
        "bridge destination token",
    ))
}

fn extract_nullifiers(ops: &[ProvedOperation]) -> (u32, Vec<String>) {
    let mut tree = 0u32;
    let mut nfs = Vec::new();
    for op in ops {
        tree = op.transaction.boundParams.treeNumber as u32;
        nfs.extend(op.transaction.nullifiers.iter().map(|nf| format!("{nf:#x}")));
    }
    (tree, nfs)
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

async fn beating<T>(work: impl Future<Output = T>, report: &Report, line: Progress) -> T {
    let report = Arc::clone(report);
    let heartbeat = tokio::spawn(async move {
        let mut beat = tokio::time::interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT);
        beat.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            beat.tick().await;
            report(line.clone());
        }
    });
    let output = work.await;
    heartbeat.abort();
    let _ = heartbeat.await;
    output
}

fn quiet() -> Report {
    Arc::new(|_| {})
}

fn private_row(token: Address, details: Token, available: U256, pending: U256) -> PrivateBalance {
    PrivateBalance {
        token: token.to_checksum(None),
        symbol: details.symbol,
        decimals: details.decimals,
        available: available.to_string(),
        pending: pending.to_string(),
    }
}

fn ceiling(gas: &[GasFigures]) -> U256 {
    gas.iter()
        .fold(U256::ZERO, |sum, g| sum + U256::from(g.limit) * U256::from(g.max_fee))
}

fn gas_figures(gas: &Gas) -> Result<GasFigures, Failure> {
    let unreadable = || Failure::invalid_request("The quote could not be read.", "quote gas");
    let figures = GasFigures {
        limit: digits(&gas.gas_limit).ok_or_else(unreadable)?,
        max_fee: digits(&gas.max_fee_per_gas).ok_or_else(unreadable)?,
        priority_fee: digits(&gas.max_priority_fee_per_gas).ok_or_else(unreadable)?,
    };
    if figures.limit == 0 || figures.priority_fee > figures.max_fee {
        return Err(unreadable());
    }
    Ok(figures)
}

fn quoted_terms(quote: &Quote) -> Result<(u128, u128), Failure> {
    let unreadable = || Failure::invalid_request("The quote could not be read.", "quote terms");
    Ok((
        digits(&quote.protocol_fee).ok_or_else(unreadable)?,
        digits(&quote.arrives).ok_or_else(unreadable)?,
    ))
}

fn short(message: impl Into<String>) -> Failure {
    Failure::new(Code::InsufficientFunds, message, "funds")
}

fn require_single_spend<'a>(
    chosen: &'a Move,
    gas: &[GasFigures],
    deposit_err: &'static str,
) -> Result<(Address, u128, &'a Destination), Failure> {
    let Move::Spend { token, amount, to } = chosen else {
        return Err(Failure::invalid_request(deposit_err, "broadcast mode"));
    };
    if gas.len() != 1 {
        return Err(out_of_date());
    }
    Ok((*token, *amount, to))
}

fn out_of_date() -> Failure {
    Failure::rejected("This quote is out of date. Get a new quote.", "quote")
}

fn sync_step_blocks(network: &Network) -> u64 {
    match network {
        Network::Test(_) => 5_000,
        Network::Arbitrum | Network::Polygon => 250_000,
        Network::Ethereum | Network::Sepolia | Network::Base => 100_000,
    }
}

/// Computes the next history-sync target block, skipping empty pre-deployment blocks on a
/// fresh wallet while never advancing past `target`.
fn next_sync_cursor(cursor: u64, deployment_block: u64, step: u64, target: u64) -> u64 {
    let floor = deployment_block.saturating_sub(1);
    let base = if cursor < floor { floor } else { cursor };
    target.min(base.saturating_add(step.max(1)))
}

fn check_eip7702_live_allowed(is_test: bool) -> Result<(), Failure> {
    if is_test { Ok(()) } else { Err(Failure::rejected("Sponsored EIP-7702 requires an external funded sponsor on live networks; use Public Broadcaster or Self-EOA.", "eip7702 live_unsupported")) }
}
fn quote_is_fresh(issued_at: u64, now: u64) -> bool { now.saturating_sub(issued_at) <= QUOTE_LIFETIME_SECS as u64 }
fn resolve_tor_circuit(prefix: &str, proxy_active: bool, is_test: bool) -> Result<Option<String>, Failure> {
    if proxy_active || is_test { Ok(Some(random_id(prefix)?)) } else { Ok(None) }
}
fn apply_inflight_spend_locks(held: &mut BTreeMap<Address, (U256, U256)>, rows: &BTreeMap<String, RecoveryRow>, wrapped_base: Address, exclude_key: Option<&str>) {
    for (key, row) in rows {
        if Some(key.as_str()) == exclude_key { continue; }
        let (Action::Send { token, amount, .. } | Action::Withdraw { token, amount, .. }) = &row.action else { continue };
        let Some(addr) = token.as_deref().map_or(Some(wrapped_base), hex_address) else { continue };
        if let Ok(amt) = amount.parse::<u128>() && let Some((avail, pend)) = held.get_mut(&addr) {
            let moved = (*avail).min(U256::from(amt));
            *avail -= moved; *pend += moved;
        }
    }
}
fn ensure_no_inflight_nullifier_collision(rows: &BTreeMap<String, RecoveryRow>, nullifiers: &[String], exclude_key: Option<&str>) -> Result<(), Failure> {
    if rows.iter().any(|(k, r)| Some(k.as_str()) != exclude_key && nullifiers.iter().any(|nf| r.nullifiers.contains(nf))) {
        return Err(Failure::rejected("A pending private transaction is already using these notes. Sync before sending again.", "in_flight_nullifier"));
    }
    Ok(())
}

async fn read_ephemeral_balances_with(
    rpc: &QuorumRpc, usdc: Address, weth: Address, addr: Address, at: BlockId,
) -> (u128, u128, u128, bool) {
    let (u, w, e) = tokio::join!(
        rpc.read_required(usdc, Erc20::balanceOfCall { owner: addr }, at),
        rpc.read_required(weth, Erc20::balanceOfCall { owner: addr }, at),
        rpc.eth_balance(addr, at),
    );
    let u = u.ok().and_then(|v| u128::try_from(v).ok());
    let w = w.ok().and_then(|v| u128::try_from(v).ok());
    let e = e.ok().and_then(|v| u128::try_from(v).ok());
    (u.unwrap_or(0), w.unwrap_or(0), e.unwrap_or(0), u.is_none() || w.is_none() || e.is_none())
}

#[cfg(test)]
mod sync_cursor_tests {
    use super::*;
    use alloy::primitives::address;

    #[test]
    fn skips_pre_deployment_blocks_and_resumes_from_saved_checkpoint() {
        assert_eq!(next_sync_cursor(0, 14_693_013, 100_000, 26_581_635), 14_793_012);
        assert_eq!(next_sync_cursor(19_400_000, 14_693_013, 100_000, 26_581_635), 19_500_000);
        assert_eq!(next_sync_cursor(26_550_000, 14_693_013, 100_000, 26_581_635), 26_581_635);
    }

    #[test]
    fn hardening_guards_cover_7702_live_gate_quote_ttl_inflight_locks_and_tor_honesty() {
        assert_eq!(check_eip7702_live_allowed(false).unwrap_err().place, "eip7702 live_unsupported");
        assert!(check_eip7702_live_allowed(true).is_ok());
        assert!(quote_is_fresh(1_000, 1_300) && !quote_is_fresh(1_000, 1_301));
        let (usdc, weth) = (address!("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"), address!("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2"));
        let rows = BTreeMap::from([("k1".to_owned(), RecoveryRow {
            action: Action::Send { token: Some(usdc.to_checksum(None)), amount: "100".into(), to: "0zk1".into() },
            mode: BroadcastMode::SelfEoa, tree: 0, nullifiers: vec!["0xaa".into()], broadcaster_url: None,
            fee_cap: Some("30".into()), created_at_unix: 1_000, expected_tx_hash: Some("0x11".into()), nonce: Some(7), priority_fee: Some(2),
        })]);
        let (mut held, mut held_retry) = (BTreeMap::from([(usdc, (U256::from(100u64), U256::ZERO))]), BTreeMap::from([(usdc, (U256::from(100u64), U256::ZERO))]));
        apply_inflight_spend_locks(&mut held, &rows, weth, None);
        apply_inflight_spend_locks(&mut held_retry, &rows, weth, Some("k1"));
        assert_eq!((held[&usdc], held_retry[&usdc]), ((U256::ZERO, U256::from(100u64)), (U256::from(100u64), U256::ZERO)));
        assert_eq!(ensure_no_inflight_nullifier_collision(&rows, &["0xaa".into()], None).unwrap_err().place, "in_flight_nullifier");
        assert!(ensure_no_inflight_nullifier_collision(&rows, &["0xaa".into()], Some("k1")).is_ok());
        assert_eq!((resolve_tor_circuit("cloak-swap", false, false).unwrap(), resolve_tor_circuit("cloak-ai-fund", false, false).unwrap()), (None, None));
        assert!(resolve_tor_circuit("cloak-swap", true, false).unwrap().is_some_and(|id| id.starts_with("cloak-swap-")));
    }

    #[tokio::test]
    async fn finance_regressions_base_gas_read_failed_settlement_and_floor_math() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let state = Arc::new(std::sync::Mutex::new((10_000_000u128, L2_EPHEMERAL_MIN_GAS_WEI - 1, false)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url: alloy::transports::http::reqwest::Url = format!("http://{}", listener.local_addr().unwrap()).parse().unwrap();
        let st = state.clone();
        let srv = tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 4096]; let n = s.read(&mut buf).await.unwrap_or(0);
                let body = std::str::from_utf8(&buf[..n]).unwrap_or("").split("\r\n\r\n").nth(1).unwrap_or("");
                let (usdc, eth, fail) = *st.lock().unwrap();
                let resp = if fail { "HTTP/1.1 500 Err\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned() } else {
                    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
                    let res = match v["method"].as_str().unwrap_or("") {
                        "eth_chainId" => "0x2105".to_owned(), "eth_getBalance" => format!("0x{eth:x}"),
                        "eth_call" if v["params"][0]["to"].as_str().unwrap_or("").eq_ignore_ascii_case("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913") => format!("0x{usdc:064x}"),
                        _ => format!("0x{:064x}", 0u128),
                    };
                    let j = serde_json::json!({"jsonrpc":"2.0","id":v["id"],"result":res}).to_string();
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{j}", j.len())
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let dir = std::env::temp_dir().join(format!("cloak-fin-qa-{}", random_id("w").unwrap())); std::fs::create_dir_all(&dir).unwrap();
        let req: OpenRequest = serde_json::from_value(serde_json::json!({ "secret": { "phrase": "test test test test test test test test test test test junk" }, "network": { "chainID": 31337, "rpc": url.as_str(), "testChain": { "chainID": 31337, "instance": "0123456789abcdef", "pool": "0x0000000000000000000000000000000000000001", "relayAdapt": "0x0000000000000000000000000000000000000002", "weth": "0x0000000000000000000000000000000000000003", "usdc": "0x0000000000000000000000000000000000000004", "deploymentBlock": 1 } }, "stateDirectory": dir })).unwrap();
        let (mut w, _) = Wallet::open(req).await.unwrap();
        w.network = Network::Base; w.rpc = QuorumRpc::new(std::slice::from_ref(&url)).unwrap();
        w.pp_live = crate::privacy_pools_live::PrivacyPoolsLiveSession::open_if_supported(8453, url.to_string(), &dir, &[9u8; 32]).unwrap();
        let eph = w.keys.derive_ephemeral_signer(0).unwrap().address();
        w.meta.ephemeral_vaults.push(EphemeralVaultRecord { address_index: 0, ephemeral_address: eph.to_checksum(None), target: "darkbloom_payout".into(), destination_chain_id: 8453, token_symbol: "USDC".into(), funded_amount_decimal: "10".into(), quote_sha256: "0".repeat(64), funding_tx_hash: "0x0".into(), destination_deposit_address: None, activation_tx_hash: None, activation_status: None, created_at_unix: 1, status: "funded".into(), sweep_tx_hash: None });
        let v_low = &w.ephemeral_vaults().await.unwrap().vaults[0];
        assert_eq!((v_low.can_sweep_on_active_network, v_low.balance_read_failed, v_low.status.as_str()), (Some(false), false, "funded"));
        let e_gas = w.sweep_ephemeral(0, &quiet()).await.unwrap_err();
        assert!(matches!(e_gas.code, Code::InsufficientFunds) && e_gas.place == "sweep ppv2 gas");
        *state.lock().unwrap() = (10_000_000, L2_EPHEMERAL_MIN_GAS_WEI, false);
        assert_eq!(w.ephemeral_vaults().await.unwrap().vaults[0].can_sweep_on_active_network, Some(true));
        assert_eq!(w.sweep_ephemeral(0, &quiet()).await.unwrap_err().place, "pp ephemeral prewarm_required");
        *state.lock().unwrap() = (0, 0, true);
        let v_err = &w.ephemeral_vaults().await.unwrap().vaults[0];
        assert_eq!((v_err.balance_read_failed, v_err.can_sweep_on_active_network, v_err.status.as_str()), (true, Some(false), "funded"));
        w.network = Network::Arbitrum;
        assert!(!w.sponsor_ephemeral_gas_if_needed(eph, L2_EPHEMERAL_MIN_GAS_WEI, "gas", "sweep gas").await.unwrap());
        assert!(matches!(w.sponsor_ephemeral_gas_if_needed(eph, L2_EPHEMERAL_MIN_GAS_WEI - 1, "gas", "sweep gas").await.unwrap_err().code, Code::InsufficientFunds));
        assert_eq!((format_units_decimal(1_239_999, 6), format_units_decimal(1_239_999 / 2, 6)), ("1.239999".into(), "0.619999".into()));
        assert_eq!((parse_decimal_to_units(&format_units_decimal(1_239_999, 6), 6).unwrap(), parse_decimal_to_units(&format_units_decimal(1_239_999 / 2, 6), 6).unwrap()), (1_239_999, 619_999));
        srv.abort(); let _ = std::fs::remove_dir_all(&dir);
    }
}
