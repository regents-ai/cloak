//! One engine session: holds the open wallet (or none yet) and serves one request at a time.

use std::{
    collections::BTreeMap,
    future::Future,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use alloy::{
    eips::BlockId,
    network::TransactionBuilder,
    primitives::{Address, B256, U256},
    rpc::types::TransactionRequest,
    signers::local::PrivateKeySigner,
};
use kohaku_railgun::{
    caip::AssetId,
    poi::types::PoiStatus,
    transact::{Spend, proved_transaction::ProvedOperation},
};
use serde::de::DeserializeOwned;
use tokio::time::MissedTickBehavior;

use crate::{
    action::{self, Destination, Move, digits, hex_address, private_address},
    artifacts::{ArtifactServer, ArtifactStore},
    broadcast,
    chain::{self, Erc20, QuorumRpc, RailgunPool},
    chains, hardware,
    keys::{self, Keys},
    network::{FeeOutput, Network, Railgun},
    phase2_views,
    phase3_swap_ai::{
        self, ExternalNotifyPayload, ExternalSwapExecutePayload, ExternalSwapQuoteRequest,
        HARD_MAX_FEE_RATIO_BPS, HARD_MAX_SLIPPAGE_BPS, QUOTE_LIFETIME_SECS,
        compute_ai_fund_quote_sha256, compute_pair_rate_e8, compute_swap_quote_sha256,
        format_units_decimal, normalize_ai_target, parse_decimal_to_units, random_id,
        verify_ai_fund_execute, verify_swap_execute, verify_swap_quote,
    },
    protocol::{
        Action, ActivityEntry, BroadcastMode, BroadcastOptions, BroadcasterSpec,
        ChainlinkOracleReference, Code, EphemeralVaultStatus, EphemeralVaultsResponse, Failure,
        Gas, Header, NewPhrase, Op, OpenRequest, Opened, PrewarmRequest, PrivacyAuditReport,
        PrivateAIFundingExecuteRequest, PrivateAIFundingExecuteResponse, PrivateAIFundingQuote,
        PrivateAIFundingQuoteRequest, PrivateBalance, PrivateSwapExecuteRequest,
        PrivateSwapExecuteResponse, PrivateSwapQuote, PrivateSwapQuoteRequest, Progress,
        PublicBalance, Quote, QuoteRequest, Reply, SendRequest, Sent, Snapshot, Step,
        SweepEphemeralRequest, SweepEphemeralResponse,
    },
    real_rails,
    state::{EphemeralVaultRecord, LeanPcsSubmissionRecord, RecoveryRow, Saved, StateFile, Token},
};

/// How often long work repeats its last progress line so the app knows the engine is alive.
const HEARTBEAT: Duration = Duration::from_secs(2);

/// An address whose transactions skip the RAILGUN contract's proof check during `eth_estimateGas`.
const VERIFICATION_BYPASS: Address = Address::new([
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0xde, 0xad,
]);

/// Test-chain faucet amounts: 10 ETH and 1,000 USDC.
const FAUCET_ETH: u128 = 10_000_000_000_000_000_000;
const FAUCET_USDC: u128 = 1_000_000_000;

/// Callback that writes one progress line to standard output.
pub type Report = Arc<dyn Fn(Progress) + Send + Sync>;

type ValidatedBroadcast = (
    Option<FeeOutput>,
    Option<crate::protocol::BroadcasterSpec>,
    Option<crate::protocol::RelayAdapt7702Spec>,
);

#[derive(Default)]
pub struct Session {
    wallet: Option<Wallet>,
}

impl Session {
    /// Parses one JSON request line and runs it.
    pub async fn handle(&mut self, line: &str, report: &Report) -> Result<Reply, Failure> {
        let Header { op } = parse(line)?;
        match op {
            Op::Phrase => phrase(),
            Op::Open => {
                let request: OpenRequest = parse(line)?;
                let (wallet, opened) = Wallet::open(request).await?;
                self.wallet = Some(wallet);
                Ok(Reply::Opened(opened))
            }
            Op::Sync => self.wallet()?.sync(report).await.map(Reply::Snapshot),
            Op::Prewarm => {
                let request: PrewarmRequest = parse(line)?;
                self.wallet()?
                    .prewarm(request.circuits.as_deref(), report)
                    .await
                    .map(Reply::Artifacts)
            }
            Op::Quote => {
                let request: QuoteRequest = parse(line)?;
                self.wallet()?
                    .quote(&request.action, &request.broadcast)
                    .await
                    .map(|q| Reply::Quote(Box::new(q)))
            }
            Op::Send => {
                let request: SendRequest = parse(line)?;
                self.wallet()?
                    .send(&request.quote, report)
                    .await
                    .map(Reply::Sent)
            }
            Op::Faucet => self.wallet()?.faucet().await.map(Reply::Snapshot),
            Op::PoolStats => self.wallet()?.pool_stats().await.map(Reply::PoolStats),
            Op::NotesAndUtxos => Ok(Reply::Notes(self.wallet()?.notes_and_utxos().await)),
            Op::ActivityHistory => Ok(Reply::Activity(self.wallet()?.activity_history())),
            Op::SupportedChains => Ok(Reply::SupportedChains(chains::supported_chains_response())),
            Op::PrivateSwapQuote => {
                let request: PrivateSwapQuoteRequest = parse(line)?;
                self.wallet()?
                    .private_swap_quote(&request)
                    .await
                    .map(|q| Reply::PrivateSwapQuote(Box::new(q)))
            }
            Op::PrivateSwapExecute => {
                let request: PrivateSwapExecuteRequest = parse(line)?;
                self.wallet()?
                    .private_swap_execute(&request, report)
                    .await
                    .map(Reply::PrivateSwapExecute)
            }
            Op::PrivateAiFundQuote => {
                let request: PrivateAIFundingQuoteRequest = parse(line)?;
                self.wallet()?
                    .private_ai_fund_quote(&request)
                    .await
                    .map(|q| Reply::PrivateAIFundingQuote(Box::new(q)))
            }
            Op::PrivateAiFundExecute => {
                let request: PrivateAIFundingExecuteRequest = parse(line)?;
                self.wallet()?
                    .private_ai_fund_execute(&request, report)
                    .await
                    .map(Reply::PrivateAIFundingExecute)
            }
            Op::EphemeralVaults => self
                .wallet()?
                .ephemeral_vaults()
                .await
                .map(Reply::EphemeralVaults),
            Op::SweepEphemeral => {
                let request: SweepEphemeralRequest = parse(line)?;
                self.wallet()?
                    .sweep_ephemeral(request.address_index, report)
                    .await
                    .map(Reply::SweepEphemeral)
            }
            Op::PrivacyAudit => self
                .wallet()?
                .privacy_audit()
                .await
                .map(Reply::PrivacyAudit),
            Op::HardwareDevices => {
                let request: hardware::HardwareDevicesRequest = parse(line)?;
                Ok(Reply::HardwareDevices(hardware::hardware_devices(&request)))
            }
            Op::HardwareDeriveWallet => {
                let request: hardware::HardwareDeriveWalletRequest = parse(line)?;
                hardware::hardware_derive_wallet(&request).map(Reply::HardwareDeriveWallet)
            }
            Op::PrivacyPoolsManifests => Ok(Reply::PrivacyPoolsManifests(
                crate::privacy_pools_tx::manifests_reply(),
            )),
            Op::PrivacyPoolsRoutes => {
                let request: crate::privacy_pools_tx::PrivacyPoolsRoutesRequest = parse(line)?;
                crate::privacy_pools_tx::routes_reply(request.chain_id)
                    .map(Reply::PrivacyPoolsRoutes)
            }
            Op::PrivacyPoolsPhase2Plan => {
                let request: crate::privacy_pools_phase2::Phase2HandoffPlanRequest = parse(line)?;
                crate::privacy_pools_phase2::build_phase2_handoff_plan(&request)
                    .map(|plan| Reply::PrivacyPoolsPhase2Plan(Box::new(plan)))
            }
            Op::PqFramesCapabilities => {
                let request: crate::frames_account::PqFramesCapabilitiesRequest = parse(line)?;
                Ok(Reply::PqFramesCapabilities(
                    crate::frames_account::capabilities_reply(request.chain_id),
                ))
            }
            Op::PqFramesPlanPreview => {
                let request: crate::frames_account::PqFramesPlanPreviewRequest = parse(line)?;
                crate::frames_account::build_dev_plan_preview(&request)
                    .map(|plan| Reply::PqFramesPlanPreview(Box::new(plan)))
            }
            Op::LeanPcsStatus => {
                let request: crate::lean_pcs::LeanPcsStatusRequest = parse(line)?;
                let wallet = self.wallet()?;
                crate::lean_pcs::handle_status(&wallet.keys, wallet.network.chain_id(), &request)
                    .map(Reply::LeanPcsStatus)
            }
            Op::LeanPcsProvePrototypeMembership => {
                let request: crate::lean_pcs::LeanPcsProveRequest = parse(line)?;
                let wallet = self.wallet()?;
                crate::lean_pcs::handle_prove_prototype(
                    wallet.network.chain_id(),
                    wallet.recovery_complete,
                    &request,
                )
                .map(Reply::LeanPcsProvePrototypeMembership)
            }
            Op::LeanPcsProveWhirClaim => {
                let request: crate::lean_pcs::LeanPcsWhirRequest = parse(line)?;
                let wallet = self.wallet()?;
                crate::lean_pcs::handle_prove_whir(
                    wallet.network.chain_id(),
                    wallet.recovery_complete,
                    &request,
                )
                .map(Reply::LeanPcsProveWhirClaim)
            }
            Op::LeanPcsBuildEnvelope => {
                let request: crate::lean_pcs::LeanPcsBuildEnvelopeRequest = parse(line)?;
                let wallet = self.wallet()?;
                let resp = crate::lean_pcs::handle_build_envelope(
                    &wallet.keys,
                    wallet.network.chain_id(),
                    wallet.recovery_complete,
                    &request,
                )
                .await?;
                wallet.lean_pcs_submissions.push(LeanPcsSubmissionRecord {
                    profile_id: resp.profile_id.clone(),
                    spec_digest_hex: resp.spec_digest_hex.clone(),
                    deps_hash_hex: resp.deps_hash_hex.clone(),
                    canonical_signing_hash_hex: resp.canonical_signing_hash_hex.clone(),
                    lifecycle_stage: resp.lifecycle_stage.clone(),
                    receipt_id: resp.receipt_id.clone(),
                    created_at_unix: unix_now() as i64,
                });
                let _ = wallet.persist_metadata_if_saved();
                Ok(Reply::LeanPcsBuildEnvelope(resp))
            }
            Op::LeanPcsBenchmark => {
                let wallet = self.wallet()?;
                crate::lean_pcs::handle_benchmark(&wallet.keys, wallet.network.chain_id())
                    .map(Reply::LeanPcsBenchmark)
            }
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

struct Wallet {
    network: Network,
    rpc: QuorumRpc,
    keys: Keys,
    state: StateFile,
    artifacts: ArtifactStore,
    _artifact_server: ArtifactServer,
    railgun: Railgun,
    tokens: BTreeMap<Address, Token>,
    recovery_rows: BTreeMap<String, RecoveryRow>,
    last_snapshot: Option<Snapshot>,
    activity_history: Vec<ActivityEntry>,
    next_ephemeral_index: u32,
    used_ephemeral_addresses: Vec<String>,
    consumed_quote_hashes: Vec<String>,
    ephemeral_vaults: Vec<EphemeralVaultRecord>,
    cached_pool_stats: Option<crate::protocol::PoolStatsSnapshot>,
    lean_pcs_submissions: Vec<LeanPcsSubmissionRecord>,
    pq_key_reservations: BTreeMap<String, u64>,
    recovery_complete: bool,
    /// The single unconsumed quote issued by `quote()`. Enforces exact binding
    /// and single-use consumption so replaying or tampering a quote cannot
    /// double-send or redirect funds.
    pending_quote: Option<Quote>,
    pending_swap_quotes: BTreeMap<String, PrivateSwapQuote>,
    pending_across_quotes: BTreeMap<String, AcrossQuoteMeta>,
    pending_ai_fund_quotes: BTreeMap<String, PrivateAIFundingQuote>,
}

/// Across v3 quote parameters captured at quote time and consumed during execution so
/// `SpokePool.depositV3` uses exact destination token & relayer exclusivity terms.
#[derive(Clone, Debug)]
struct AcrossQuoteMeta {
    output_token: Address,
    output_decimals: u8,
    quote_timestamp: u32,
    fill_deadline: u32,
    exclusive_relayer: Address,
    exclusivity_deadline: u32,
}

/// Gas figures of one transaction, read from a quote.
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
            crate::protocol::Secret::Phrase(phrase) => keys::from_phrase(phrase).map_err(|_| {
                Failure::new(
                    Code::InvalidSecret,
                    "That recovery phrase is not valid.",
                    "phrase",
                )
            })?,
            crate::protocol::Secret::ViewingKey(key) => {
                keys::from_viewing_key(key).map_err(|_| {
                    Failure::new(
                        Code::InvalidSecret,
                        "That viewing key is not valid.",
                        "viewing key",
                    )
                })?
            }
        };
        drop(secret);
        if !state_directory.is_absolute() {
            return Err(Failure::invalid_request(
                "The wallet folder must be a full path.",
                "state folder",
            ));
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
            crate::state::remove_other_instances(
                &state_directory,
                &prefix,
                &legacy_name,
                state.path(),
            )?;
        }
        let (
            checkpoint,
            snapshot,
            tokens,
            recovery_rows,
            activity_history,
            next_ephemeral_index,
            used_ephemeral_addresses,
            consumed_quote_hashes,
            ephemeral_vaults,
            cached_pool_stats,
            lean_pcs_submissions,
            pq_key_reservations,
            recovery_complete,
        ) = match state.load()? {
            Some(Saved {
                checkpoint,
                snapshot,
                tokens,
                recovery_rows,
                activity_history,
                next_ephemeral_index,
                used_ephemeral_addresses,
                consumed_quote_hashes,
                ephemeral_vaults,
                cached_pool_stats,
                lean_pcs_submissions,
                pq_key_reservations,
                recovery_complete,
            }) => (
                Some(checkpoint),
                Some(snapshot),
                tokens,
                recovery_rows,
                activity_history,
                next_ephemeral_index,
                used_ephemeral_addresses,
                consumed_quote_hashes,
                ephemeral_vaults,
                cached_pool_stats,
                lean_pcs_submissions,
                pq_key_reservations,
                recovery_complete,
            ),
            None => (
                None,
                None,
                BTreeMap::new(),
                BTreeMap::new(),
                Vec::new(),
                0,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                None,
                Vec::new(),
                BTreeMap::new(),
                true,
            ),
        };

        let artifacts = ArtifactStore::new(&state_directory, require_prewarmed_artifacts)?;
        let artifact_status = artifacts.status();
        let (subsquid_ep, poi_ep) = if network.is_test() {
            (None, None)
        } else {
            let cfg = network.config();
            (Some(cfg.subsquid_endpoint), Some(cfg.poi_endpoint))
        };
        let artifact_server =
            ArtifactServer::start_with_relay(artifacts.clone(), subsquid_ep, poi_ep).await?;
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
            public_address: keys
                .public
                .as_ref()
                .map(|signer| signer.address().to_checksum(None)),
            can_send: keys.public.is_some(),
            snapshot: snapshot.clone(),
            artifacts: artifact_status,
            poi_posture: network.poi_posture().to_owned(),
            rpc_quorum_count: rpc.endpoint_count(),
            pending_recovery_keys: recovery_rows.keys().cloned().collect(),
        };
        let wallet = Self {
            network,
            rpc,
            keys,
            state,
            artifacts,
            _artifact_server: artifact_server,
            railgun,
            tokens,
            recovery_rows,
            last_snapshot: snapshot,
            activity_history,
            next_ephemeral_index,
            used_ephemeral_addresses,
            consumed_quote_hashes,
            ephemeral_vaults,
            cached_pool_stats,
            lean_pcs_submissions,
            pq_key_reservations,
            recovery_complete,
            pending_quote: None,
            pending_swap_quotes: BTreeMap::new(),
            pending_across_quotes: BTreeMap::new(),
            pending_ai_fund_quotes: BTreeMap::new(),
        };
        Ok((wallet, opened))
    }

    async fn prewarm(
        &mut self,
        circuits: Option<&[String]>,
        report: &Report,
    ) -> Result<crate::protocol::ArtifactStatus, Failure> {
        self.artifacts.prewarm(circuits, report).await
    }

    async fn sync(&mut self, report: &Report) -> Result<Snapshot, Failure> {
        self.rpc.check_chain(self.network.chain_id()).await?;
        self.refresh(report).await
    }

    async fn quote(
        &mut self,
        action: &Action,
        options: &BroadcastOptions,
    ) -> Result<Quote, Failure> {
        let owner = self.sender()?.address();
        let chosen = Move::parse(action, self.network.chain_id())?;
        self.rpc.check_chain(self.network.chain_id()).await?;

        // Deposits (shields) always originate from the user's public EOA.
        if matches!(chosen, Move::Deposit { .. }) && options.mode != BroadcastMode::SelfEoa {
            return Err(Failure::invalid_request(
                "Deposits must be submitted from the public wallet.",
                "broadcast mode",
            ));
        }

        // Parse & validate any gasless broadcast parameters upfront.
        let (fee_output, broadcaster_spec, relay7702_spec) =
            self.validate_broadcast_options(&chosen, options)?;

        // If retrying an in-flight gasless broadcast, verify none of the earlier nullifiers
        // already confirmed on-chain (prevents double-payment before even quoting).
        if let Some(ref key) = options.retry_recovery_key {
            self.ensure_retry_not_already_spent(key).await?;
        }

        self.check_funds(&chosen, owner, fee_output.as_ref())
            .await?;

        let used = match &chosen {
            Move::Deposit { token, amount } => {
                let transactions = self.deposit_transactions(*token, *amount, owner).await?;
                chain::simulate(self.rpc.primary(), transactions).await?
            }
            Move::Spend { token, amount, to } => {
                let adapt = relay7702_spec.as_ref().map(|spec| {
                    let contract = hex_address(&spec.contract).expect("validated contract");
                    let tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                    let dummy_eoa = PrivateKeySigner::random().address();
                    (
                        contract,
                        broadcast::compute_7702_adapt_params(tip, 1, dummy_eoa),
                    )
                });
                let spends = self
                    .spends(*token, *amount, to, fee_output.as_ref(), adapt)
                    .await?;
                let dummy = self.railgun.prove_dummy(&spends, &mut rand::rng()).await?;
                let estimate = dummy.tx_data.from(VERIFICATION_BYPASS);
                vec![chain::estimate_gas(self.rpc.primary(), estimate).await?]
            }
        };

        let (max_fee, priority_fee) = chain::fees(self.rpc.primary()).await?;
        let gas: Vec<GasFigures> = used
            .into_iter()
            .map(|used| GasFigures {
                limit: used + used / 5,
                max_fee,
                priority_fee,
            })
            .collect();
        let network_fee = ceiling(&gas);

        let oracle_sanity = match options.mode {
            BroadcastMode::SelfEoa => {
                self.check_network_fee(&chosen, owner, network_fee).await?;
                None
            }
            BroadcastMode::PublicBroadcaster => {
                let spec = broadcaster_spec
                    .as_ref()
                    .expect("validated broadcaster spec");
                let fee_token = hex_address(&spec.fee_token).expect("validated fee token");
                let fee_amount = digits::<u128>(&spec.fee_amount).expect("validated fee");
                let max_cap = digits::<u128>(&spec.max_fee_cap).expect("validated cap");
                let sanity = broadcast::check_broadcaster_fee_sanity(
                    &self.rpc,
                    self.network.oracle_feeds(),
                    fee_token,
                    self.network.config().wrapped_base_token,
                    self.network.usdc(),
                    network_fee,
                    fee_amount,
                    max_cap,
                )
                .await?;
                Some(sanity)
            }
            BroadcastMode::RelayAdapt7702 => {
                let spec = relay7702_spec.as_ref().expect("validated 7702 spec");
                let max_tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                if U256::from(max_tip) < network_fee {
                    return Err(Failure::new(
                        Code::Rejected,
                        "The EIP-7702 coinbase fee cap is lower than the estimated network fee.",
                        "eip7702 fee cap",
                    ));
                }
                None
            }
            BroadcastMode::LeanPcsBuilder | BroadcastMode::DaisugiProofWrapper => {
                return Err(Failure::invalid_request(
                    "Use lean_pcs_build_envelope for experimental EIP-8141/8288 frame transactions.",
                    "lean_pcs mode",
                ));
            }
        };

        let protocol_fee = self.protocol_fee(&chosen).await?;
        let arrives = chosen.amount().checked_sub(protocol_fee).ok_or_else(|| {
            Failure::new(
                Code::Network,
                "The network gave a wrong answer.",
                "protocol fee",
            )
        })?;
        let quote = Quote {
            action: chosen.action(),
            protocol_fee: protocol_fee.to_string(),
            arrives: arrives.to_string(),
            network_fee: network_fee.to_string(),
            transactions: gas
                .iter()
                .map(|figures| Gas {
                    gas_limit: figures.limit.to_string(),
                    max_fee_per_gas: figures.max_fee.to_string(),
                    max_priority_fee_per_gas: figures.priority_fee.to_string(),
                })
                .collect(),
            broadcast_mode: options.mode,
            broadcaster: broadcaster_spec,
            relay_adapt_7702: relay7702_spec,
            oracle_sanity,
            retry_recovery_key: options.retry_recovery_key.clone(),
        };
        self.pending_quote = Some(quote.clone());
        Ok(quote)
    }

    /// Recomputes everything from the quote's action and enforces single-use exact quote
    /// binding, live pool fee re-check, Chainlink oracle sanity (for broadcasters), and
    /// shared-nullifier mutual exclusion on alternate-broadcaster retries.
    async fn send(&mut self, quote: &Quote, report: &Report) -> Result<Sent, Failure> {
        let signer = self.sender()?;
        let owner = signer.address();
        let chosen = Move::parse(&quote.action, self.network.chain_id())?;
        let gas = quote
            .transactions
            .iter()
            .map(gas_figures)
            .collect::<Result<Vec<_>, _>>()?;
        let terms = quoted_terms(quote)?;
        let options = BroadcastOptions {
            mode: quote.broadcast_mode,
            broadcaster: quote.broadcaster.clone(),
            relay_adapt_7702: quote.relay_adapt_7702.clone(),
            retry_recovery_key: quote.retry_recovery_key.clone(),
        };
        let (fee_output, broadcaster_spec, relay7702_spec) =
            self.validate_broadcast_options(&chosen, &options)?;

        self.rpc.check_chain(self.network.chain_id()).await?;
        self.check_funds(&chosen, owner, fee_output.as_ref())
            .await?;

        let protocol_fee = self.protocol_fee(&chosen).await?;
        let arrives = chosen.amount().checked_sub(protocol_fee).ok_or_else(|| {
            Failure::new(
                Code::Network,
                "The network gave a wrong answer.",
                "protocol fee",
            )
        })?;
        if terms != (protocol_fee, arrives) {
            return Err(out_of_date());
        }

        match quote.broadcast_mode {
            BroadcastMode::SelfEoa => {
                self.check_network_fee(&chosen, owner, ceiling(&gas))
                    .await?;
            }
            BroadcastMode::PublicBroadcaster => {
                let spec = broadcaster_spec
                    .as_ref()
                    .expect("validated broadcaster spec");
                let fee_token = hex_address(&spec.fee_token).expect("validated fee token");
                let fee_amount = digits::<u128>(&spec.fee_amount).expect("validated fee");
                let max_cap = digits::<u128>(&spec.max_fee_cap).expect("validated cap");
                broadcast::check_broadcaster_fee_sanity(
                    &self.rpc,
                    self.network.oracle_feeds(),
                    fee_token,
                    self.network.config().wrapped_base_token,
                    self.network.usdc(),
                    ceiling(&gas),
                    fee_amount,
                    max_cap,
                )
                .await?;
            }
            BroadcastMode::RelayAdapt7702 => {}
            BroadcastMode::LeanPcsBuilder | BroadcastMode::DaisugiProofWrapper => {
                return Err(Failure::invalid_request(
                    "Use lean_pcs_build_envelope for experimental EIP-8141/8288 frame transactions.",
                    "lean_pcs mode",
                ));
            }
        }

        if self.pending_quote.as_ref() != Some(quote) {
            return Err(out_of_date());
        }
        // Consume the quote before proving/submitting so a duplicate or replayed `send`
        // can never double-broadcast.
        self.pending_quote = None;

        // If retrying a pending gasless broadcast, ensure earlier nullifiers did not land.
        let retry_prev_nullifiers = if let Some(ref key) = quote.retry_recovery_key {
            Some(self.ensure_retry_not_already_spent(key).await?)
        } else {
            None
        };

        match quote.broadcast_mode {
            BroadcastMode::SelfEoa => {
                let (transactions, operations) = match &chosen {
                    Move::Deposit { token, amount } => {
                        let transactions =
                            self.deposit_transactions(*token, *amount, owner).await?;
                        if transactions.len() != gas.len() {
                            return Err(out_of_date());
                        }
                        (transactions, Vec::new())
                    }
                    Move::Spend { token, amount, to } => {
                        if gas.len() != 1 {
                            return Err(out_of_date());
                        }
                        report(Progress::Step {
                            step: Step::Proving,
                        });
                        let spends = self.spends(*token, *amount, to, None, None).await?;
                        let proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
                        (vec![proved.tx_data], proved.proved_operations)
                    }
                };
                let transactions = transactions
                    .into_iter()
                    .zip(&gas)
                    .map(|(transaction, figures)| {
                        transaction
                            .from(owner)
                            .gas_limit(figures.limit)
                            .max_fee_per_gas(figures.max_fee)
                            .max_priority_fee_per_gas(figures.priority_fee)
                    })
                    .collect();
                let outcome = self.submit(&signer, transactions, report).await;
                if let Err(ref err) = outcome
                    && matches!(err.code, Code::Rejected | Code::Reverted)
                {
                    self.railgun.discard(&operations).await;
                }
                let hashes = outcome?;
                if let Some(first_hash) = hashes.first() {
                    self.record_action_activity(
                        &quote.action,
                        &quote.protocol_fee,
                        &first_hash.to_string(),
                        BroadcastMode::SelfEoa,
                    );
                }
                let snapshot = self.refresh(&quiet()).await.map_err(|failure| {
                    Failure::new(
                        failure.code,
                        "It went through, but the wallet could not update. Sync to see your balance.",
                        failure.place,
                    )
                })?;
                Ok(Sent {
                    transactions: hashes.iter().map(ToString::to_string).collect(),
                    snapshot,
                    broadcast_mode: BroadcastMode::SelfEoa,
                    recovery_key: None,
                    broadcaster_used_url: None,
                    broadcaster_failover_attempts: 0,
                })
            }

            BroadcastMode::PublicBroadcaster => {
                let spec = broadcaster_spec
                    .as_ref()
                    .expect("validated broadcaster spec");
                let Move::Spend { token, amount, to } = &chosen else {
                    return Err(Failure::invalid_request(
                        "Deposits cannot use a broadcaster.",
                        "broadcast mode",
                    ));
                };
                if gas.len() != 1 {
                    return Err(out_of_date());
                }
                report(Progress::Step {
                    step: Step::Proving,
                });
                let spends = self
                    .spends(*token, *amount, to, fee_output.as_ref(), None)
                    .await?;
                let mut proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
                let (tree, primary_nullifiers) = extract_nullifiers(&proved.proved_operations);

                // Shared-nullifier double-payment guard on manual alternate-broadcaster retry.
                if let Some(prev_nfs) = &retry_prev_nullifiers
                    && let Err(err) =
                        broadcast::require_shared_nullifier(prev_nfs, &primary_nullifiers)
                {
                    self.railgun.discard(&proved.proved_operations).await;
                    return Err(err);
                }

                // Persist encrypted opaque HMAC-keyed RecoveryRow BEFORE network submit
                // so a crash or hung broadcaster never loses track of committed nullifiers.
                let recovery_key = self.state.recovery_row_key(tree, &primary_nullifiers);
                let row = RecoveryRow {
                    action: quote.action.clone(),
                    mode: BroadcastMode::PublicBroadcaster,
                    tree,
                    nullifiers: primary_nullifiers.clone(),
                    broadcaster_url: Some(spec.url.clone()),
                    fee_cap: Some(spec.max_fee_cap.clone()),
                    created_at_unix: unix_now(),
                };
                self.recovery_rows.insert(recovery_key.clone(), row);
                if let Err(err) = self.persist_metadata_if_saved() {
                    self.recovery_rows.remove(&recovery_key);
                    self.railgun.discard(&proved.proved_operations).await;
                    return Err(err);
                }

                // Pre-broadcast simulation from a neutral non-bypass address so eth_simulateV1
                // verifies the REAL Groth16 proof on-chain without ever linking the user's EOA.
                let neutral_relayer =
                    Address::new([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
                let sim_tx = proved.tx_data.clone().from(neutral_relayer);
                if let Err(err) = chain::simulate(self.rpc.primary(), vec![sim_tx]).await {
                    self.recovery_rows.remove(&recovery_key);
                    let _ = self.persist_metadata_if_saved();
                    self.railgun.discard(&proved.proved_operations).await;
                    return Err(err);
                }

                report(Progress::Step {
                    step: Step::Sending,
                });
                let pool_addr = self.network.config().railgun_smart_wallet;
                let target_contract = proved
                    .tx_data
                    .to
                    .and_then(|kind| kind.to().copied())
                    .unwrap_or(pool_addr);

                let mut used_url = spec.url.clone();
                let mut failover_attempts = 0usize;
                let mut primary_attempt_res = broadcast::submit_to_broadcaster(
                    spec,
                    self.network.chain_id(),
                    target_contract,
                    &proved.tx_data,
                    &primary_nullifiers,
                )
                .await;

                // Automatic multi-broadcaster failover on network/5xx failure:
                // 1. Query on-chain `RailgunSmartWallet.nullifiers(tree, nf)` BEFORE every retry
                //    so we never double-pay if the previous broadcaster actually mined.
                // 2. If fallback has the same `0zk` fee address, reuse the exact proved payload;
                //    otherwise re-prove with the fallback's `0zk` address and MANDATE
                //    `require_shared_nullifier` so RAILGUN enforces mutual exclusion on-chain.
                if let Err(ref primary_err) = primary_attempt_res
                    && matches!(primary_err.code, Code::Network)
                    && !spec.fallback_broadcasters.is_empty()
                {
                    let parsed_primary_nfs: Vec<B256> = primary_nullifiers
                        .iter()
                        .filter_map(|hex_nf| hex_nf.parse::<B256>().ok())
                        .collect();
                    let fee_token = hex_address(&spec.fee_token).expect("validated fee token");
                    let fee_amount = digits::<u128>(&spec.fee_amount).expect("validated fee");

                    for fb in &spec.fallback_broadcasters {
                        failover_attempts += 1;
                        if broadcast::any_nullifier_spent_on_chain(
                            self.rpc.primary(),
                            pool_addr,
                            tree,
                            &parsed_primary_nfs,
                        )
                        .await?
                        {
                            self.recovery_rows.remove(&recovery_key);
                            let _ = self.persist_metadata_if_saved();
                            self.railgun.discard(&proved.proved_operations).await;
                            return Err(Failure::new(
                                Code::Rejected,
                                "An earlier broadcast already confirmed on-chain. Sync to see your balance.",
                                "failover nullifier spent",
                            ));
                        }

                        let fb_spec = BroadcasterSpec {
                            url: fb.url.clone(),
                            railgun_address: fb.railgun_address.clone(),
                            fee_token: spec.fee_token.clone(),
                            fee_amount: spec.fee_amount.clone(),
                            max_fee_cap: spec.max_fee_cap.clone(),
                            fallback_broadcasters: Vec::new(),
                        };

                        let active_nfs = if fb.railgun_address == spec.railgun_address {
                            primary_nullifiers.clone()
                        } else {
                            // Different broadcaster 0zk address: release in-memory lock, re-prove
                            // with fallback fee address, and strictly enforce shared-nullifier
                            // mutual exclusion against the original proof!
                            self.railgun.discard(&proved.proved_operations).await;
                            let fb_fee_to =
                                private_address(&fb.railgun_address, self.network.chain_id())?;
                            let fb_fee = FeeOutput {
                                to: fb_fee_to,
                                token: fee_token,
                                amount: fee_amount,
                            };
                            report(Progress::Step {
                                step: Step::Proving,
                            });
                            let fb_spends = self
                                .spends(*token, *amount, to, Some(&fb_fee), None)
                                .await?;
                            let fb_proved =
                                self.railgun.prove(&fb_spends, &mut rand::rng()).await?;
                            let (_fb_tree, fb_nfs) =
                                extract_nullifiers(&fb_proved.proved_operations);
                            if let Err(err) =
                                broadcast::require_shared_nullifier(&primary_nullifiers, &fb_nfs)
                            {
                                self.railgun.discard(&fb_proved.proved_operations).await;
                                return Err(err);
                            }
                            if let Some(prev_nfs) = &retry_prev_nullifiers
                                && let Err(err) =
                                    broadcast::require_shared_nullifier(prev_nfs, &fb_nfs)
                            {
                                self.railgun.discard(&fb_proved.proved_operations).await;
                                return Err(err);
                            }
                            let fb_sim = fb_proved.tx_data.clone().from(neutral_relayer);
                            if let Err(err) =
                                chain::simulate(self.rpc.primary(), vec![fb_sim]).await
                            {
                                self.railgun.discard(&fb_proved.proved_operations).await;
                                return Err(err);
                            }
                            if let Some(existing) = self.recovery_rows.get_mut(&recovery_key) {
                                for nf in &fb_nfs {
                                    if !existing.nullifiers.contains(nf) {
                                        existing.nullifiers.push(nf.clone());
                                    }
                                }
                                existing.broadcaster_url = Some(fb.url.clone());
                            }
                            let _ = self.persist_metadata_if_saved();
                            proved = fb_proved;
                            fb_nfs
                        };

                        report(Progress::Step {
                            step: Step::Sending,
                        });
                        let fb_target = proved
                            .tx_data
                            .to
                            .and_then(|kind| kind.to().copied())
                            .unwrap_or(pool_addr);
                        match broadcast::submit_to_broadcaster(
                            &fb_spec,
                            self.network.chain_id(),
                            fb_target,
                            &proved.tx_data,
                            &active_nfs,
                        )
                        .await
                        {
                            Ok(hash) => {
                                used_url = fb.url.clone();
                                primary_attempt_res = Ok(hash);
                                break;
                            }
                            Err(err) => {
                                primary_attempt_res = Err(err);
                            }
                        }
                    }
                }

                let tx_hash = match primary_attempt_res {
                    Ok(hash) => hash,
                    Err(err) => {
                        // Release Kohaku's in-memory pending-spend lock so a shared-nullifier
                        // retry can re-select the exact same input note. Keep the encrypted
                        // RecoveryRow on disk when the outcome is network-ambiguous so any
                        // alternate-broadcaster retry enforces on-chain nullifier & shared-input
                        // double-payment protection!
                        self.railgun.discard(&proved.proved_operations).await;
                        if matches!(err.code, Code::Rejected) && failover_attempts == 0 {
                            self.recovery_rows.remove(&recovery_key);
                            let _ = self.persist_metadata_if_saved();
                        }
                        return Err(err);
                    }
                };

                report(Progress::Step {
                    step: Step::Confirming,
                });
                let confirmed = match broadcast::confirm_by_hash(self.rpc.primary(), tx_hash).await
                {
                    Ok(hash) => hash,
                    Err(err) => {
                        if matches!(err.code, Code::Reverted) {
                            self.recovery_rows.remove(&recovery_key);
                            let _ = self.persist_metadata_if_saved();
                            self.railgun.discard(&proved.proved_operations).await;
                        }
                        return Err(err);
                    }
                };

                self.recovery_rows.remove(&recovery_key);
                if let Some(ref prev_key) = quote.retry_recovery_key {
                    self.recovery_rows.remove(prev_key);
                }
                self.record_action_activity(
                    &quote.action,
                    &spec.fee_amount,
                    &confirmed.to_string(),
                    BroadcastMode::PublicBroadcaster,
                );
                let _ = self.persist_metadata_if_saved();
                let snapshot = self.refresh(&quiet()).await.map_err(|failure| {
                    Failure::new(
                        failure.code,
                        "It went through, but the wallet could not update. Sync to see your balance.",
                        failure.place,
                    )
                })?;
                Ok(Sent {
                    transactions: vec![confirmed.to_string()],
                    snapshot,
                    broadcast_mode: BroadcastMode::PublicBroadcaster,
                    recovery_key: Some(recovery_key),
                    broadcaster_used_url: Some(used_url),
                    broadcaster_failover_attempts: failover_attempts,
                })
            }

            BroadcastMode::RelayAdapt7702 => {
                let spec = relay7702_spec.as_ref().expect("validated 7702 spec");
                let Move::Spend { token, amount, to } = &chosen else {
                    return Err(Failure::invalid_request(
                        "Deposits cannot use RelayAdapt7702.",
                        "broadcast mode",
                    ));
                };
                if gas.len() != 1 {
                    return Err(out_of_date());
                }
                let contract = hex_address(&spec.contract).expect("validated contract");
                let max_tip = digits::<u128>(&spec.max_coinbase_tip).expect("validated tip");
                // Fresh, zero-ETH ephemeral EOA with zero link to the user's wallet.
                let ephemeral = PrivateKeySigner::random();
                let adapt_params = broadcast::compute_7702_adapt_params(
                    max_tip,
                    gas[0].max_fee,
                    ephemeral.address(),
                );
                report(Progress::Step {
                    step: Step::Proving,
                });
                let spends = self
                    .spends(*token, *amount, to, None, Some((contract, adapt_params)))
                    .await?;
                let proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
                let (tree, primary_nullifiers) = extract_nullifiers(&proved.proved_operations);
                let calldata = proved
                    .tx_data
                    .input
                    .input()
                    .ok_or_else(|| Failure::internal("7702 calldata"))?;
                let (_tx_hash, raw_tx) = broadcast::build_signed_eip7702_tx(
                    self.network.chain_id(),
                    contract,
                    calldata,
                    max_tip,
                    adapt_params,
                    gas[0].limit,
                    gas[0].max_fee,
                    gas[0].priority_fee,
                    &ephemeral,
                )?;

                // Persist encrypted RecoveryRow BEFORE builder submission so a timeout or
                // crash never loses track of committed nullifiers.
                let recovery_key = self.state.recovery_row_key(tree, &primary_nullifiers);
                let row = RecoveryRow {
                    action: quote.action.clone(),
                    mode: BroadcastMode::RelayAdapt7702,
                    tree,
                    nullifiers: primary_nullifiers,
                    broadcaster_url: Some(spec.builder_rpc.clone()),
                    fee_cap: Some(spec.max_coinbase_tip.clone()),
                    created_at_unix: unix_now(),
                };
                self.recovery_rows.insert(recovery_key.clone(), row);
                if let Err(err) = self.persist_metadata_if_saved() {
                    self.recovery_rows.remove(&recovery_key);
                    self.railgun.discard(&proved.proved_operations).await;
                    return Err(err);
                }

                report(Progress::Step {
                    step: Step::Sending,
                });
                let submitted = match broadcast::submit_eip7702_to_builder(spec, &raw_tx).await {
                    Ok(hash) => hash,
                    Err(err) => {
                        if matches!(err.code, Code::Rejected) {
                            self.recovery_rows.remove(&recovery_key);
                            let _ = self.persist_metadata_if_saved();
                            self.railgun.discard(&proved.proved_operations).await;
                        }
                        return Err(err);
                    }
                };
                report(Progress::Step {
                    step: Step::Confirming,
                });
                let confirmed =
                    match broadcast::confirm_by_hash(self.rpc.primary(), submitted).await {
                        Ok(hash) => hash,
                        Err(err) => {
                            if matches!(err.code, Code::Reverted) {
                                self.recovery_rows.remove(&recovery_key);
                                let _ = self.persist_metadata_if_saved();
                                self.railgun.discard(&proved.proved_operations).await;
                            }
                            return Err(err);
                        }
                    };
                self.recovery_rows.remove(&recovery_key);
                if let Some(ref prev_key) = quote.retry_recovery_key {
                    self.recovery_rows.remove(prev_key);
                }
                self.record_action_activity(
                    &quote.action,
                    &spec.max_coinbase_tip,
                    &confirmed.to_string(),
                    BroadcastMode::RelayAdapt7702,
                );
                let _ = self.persist_metadata_if_saved();
                let snapshot = self.refresh(&quiet()).await.map_err(|failure| {
                    Failure::new(
                        failure.code,
                        "It went through, but the wallet could not update. Sync to see your balance.",
                        failure.place,
                    )
                })?;
                Ok(Sent {
                    transactions: vec![confirmed.to_string()],
                    snapshot,
                    broadcast_mode: BroadcastMode::RelayAdapt7702,
                    recovery_key: Some(recovery_key),
                    broadcaster_used_url: Some(spec.builder_rpc.clone()),
                    broadcaster_failover_attempts: 0,
                })
            }
            BroadcastMode::LeanPcsBuilder | BroadcastMode::DaisugiProofWrapper => {
                Err(Failure::invalid_request(
                    "Use lean_pcs_build_envelope for experimental EIP-8141/8288 frame transactions.",
                    "lean_pcs mode",
                ))
            }
        }
    }

    async fn faucet(&mut self) -> Result<Snapshot, Failure> {
        if !self.network.is_test() {
            return Err(Failure::new(
                Code::NotTestChain,
                "The faucet only works on the test chain.",
                "faucet",
            ));
        }
        let owner = self
            .keys
            .public
            .as_ref()
            .map(PrivateKeySigner::address)
            .ok_or_else(|| {
                Failure::new(
                    Code::ViewOnly,
                    "A view-only wallet has no public address.",
                    "faucet",
                )
            })?;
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

    fn validate_broadcast_options(
        &self,
        chosen: &Move,
        options: &BroadcastOptions,
    ) -> Result<ValidatedBroadcast, Failure> {
        match options.mode {
            BroadcastMode::SelfEoa => Ok((None, None, None)),
            BroadcastMode::PublicBroadcaster => {
                let spec = options.broadcaster.clone().ok_or_else(|| {
                    Failure::invalid_request(
                        "Choose a broadcaster before requesting a gasless quote.",
                        "broadcaster",
                    )
                })?;
                if !spec.url.starts_with("https://")
                    && !(self.network.is_test() && spec.url.starts_with("http://127.0.0.1:"))
                {
                    return Err(Failure::invalid_request(
                        "The broadcaster URL must use HTTPS.",
                        "broadcaster url",
                    ));
                }
                let to = private_address(&spec.railgun_address, self.network.chain_id())?;
                let fee_token = hex_address(&spec.fee_token).ok_or_else(|| {
                    Failure::invalid_request("The broadcaster fee token is not valid.", "fee token")
                })?;
                let fee_amount = digits::<u128>(&spec.fee_amount).ok_or_else(|| {
                    Failure::invalid_request("The broadcaster fee is not valid.", "fee amount")
                })?;
                let max_cap = digits::<u128>(&spec.max_fee_cap).ok_or_else(|| {
                    Failure::invalid_request("The maximum fee cap is not valid.", "fee cap")
                })?;
                if fee_amount == 0 || fee_amount > max_cap {
                    return Err(Failure::new(
                        Code::Rejected,
                        "The broadcaster's fee exceeds your maximum fee cap.",
                        "broadcaster fee cap",
                    ));
                }
                if let Move::Spend { token, .. } = chosen
                    && fee_token != *token
                {
                    return Err(Failure::invalid_request(
                        "The broadcaster fee must be paid in the token being sent.",
                        "fee token match",
                    ));
                }
                for fb in &spec.fallback_broadcasters {
                    if !fb.url.starts_with("https://")
                        && !(self.network.is_test() && fb.url.starts_with("http://127.0.0.1:"))
                    {
                        return Err(Failure::invalid_request(
                            "Every fallback broadcaster URL must use HTTPS.",
                            "fallback broadcaster url",
                        ));
                    }
                    private_address(&fb.railgun_address, self.network.chain_id())?;
                }
                Ok((
                    Some(FeeOutput {
                        to,
                        token: fee_token,
                        amount: fee_amount,
                    }),
                    Some(spec),
                    None,
                ))
            }
            BroadcastMode::RelayAdapt7702 => {
                let spec = options.relay_adapt_7702.clone().ok_or_else(|| {
                    Failure::invalid_request(
                        "Configure a RelayAdapt7702 contract and block builder RPC first.",
                        "eip7702 config",
                    )
                })?;
                if hex_address(&spec.contract).is_none() {
                    return Err(Failure::invalid_request(
                        "The RelayAdapt7702 contract address is not valid.",
                        "eip7702 contract",
                    ));
                }
                if !spec.builder_rpc.starts_with("https://")
                    && !(self.network.is_test()
                        && spec.builder_rpc.starts_with("http://127.0.0.1:"))
                {
                    return Err(Failure::invalid_request(
                        "The block builder RPC must use HTTPS.",
                        "eip7702 builder",
                    ));
                }
                let tip = digits::<u128>(&spec.max_coinbase_tip).ok_or_else(|| {
                    Failure::invalid_request("The EIP-7702 fee cap is not valid.", "eip7702 tip")
                })?;
                if tip == 0 {
                    return Err(Failure::invalid_request(
                        "The EIP-7702 fee cap must be greater than zero.",
                        "eip7702 tip",
                    ));
                }
                Ok((None, None, Some(spec)))
            }
            BroadcastMode::LeanPcsBuilder | BroadcastMode::DaisugiProofWrapper => {
                Err(Failure::invalid_request(
                    "Use lean_pcs_build_envelope for experimental EIP-8141/8288 frame transactions.",
                    "lean_pcs mode",
                ))
            }
        }
    }

    async fn ensure_retry_not_already_spent(&self, key: &str) -> Result<Vec<String>, Failure> {
        let row = self.recovery_rows.get(key).ok_or_else(|| {
            Failure::invalid_request(
                "No pending broadcast matches that recovery key.",
                "retry key",
            )
        })?;
        let parsed_nfs: Vec<B256> = row
            .nullifiers
            .iter()
            .filter_map(|hex_nf| hex_nf.parse::<B256>().ok())
            .collect();
        if broadcast::any_nullifier_spent_on_chain(
            self.rpc.primary(),
            self.network.config().railgun_smart_wallet,
            row.tree,
            &parsed_nfs,
        )
        .await?
        {
            return Err(Failure::new(
                Code::Rejected,
                "An earlier broadcast already confirmed on-chain. Sync to see your balance.",
                "nullifier spent",
            ));
        }
        Ok(row.nullifiers.clone())
    }

    /// The signer that pays public gas, or a view-only refusal.
    fn sender(&self) -> Result<PrivateKeySigner, Failure> {
        self.keys.public.clone().ok_or_else(|| {
            Failure::new(
                Code::ViewOnly,
                "This wallet is view-only and cannot send.",
                "view-only",
            )
        })
    }

    /// Syncs the private history, prunes any recovery rows whose nullifiers already
    /// confirmed on-chain, reads every balance at the synced block, and saves the state.
    async fn refresh(&mut self, report: &Report) -> Result<Snapshot, Failure> {
        let target = self.rpc.block_number().await?;
        self.sync_to(target, report).await?;
        self.prune_confirmed_recovery_rows().await;
        let block = self.railgun.synced_block();
        let snapshot = self.snapshot(block).await?;
        self.last_snapshot = Some(snapshot.clone());
        self.save_state(&snapshot)?;
        Ok(snapshot)
    }

    async fn prune_confirmed_recovery_rows(&mut self) {
        if self.recovery_rows.is_empty() {
            return;
        }
        let pool = self.network.config().railgun_smart_wallet;
        let mut confirmed_keys = Vec::new();
        for (key, row) in &self.recovery_rows {
            let parsed_nfs: Vec<B256> = row
                .nullifiers
                .iter()
                .filter_map(|hex_nf| hex_nf.parse::<B256>().ok())
                .collect();
            if parsed_nfs.is_empty() {
                continue;
            }
            if matches!(
                broadcast::any_nullifier_spent_on_chain(
                    self.rpc.primary(),
                    pool,
                    row.tree,
                    &parsed_nfs,
                )
                .await,
                Ok(true)
            ) {
                confirmed_keys.push(key.clone());
            }
        }
        for key in confirmed_keys {
            self.recovery_rows.remove(&key);
        }
    }

    fn save_state(&self, snapshot: &Snapshot) -> Result<(), Failure> {
        self.state.save(&Saved {
            checkpoint: self.railgun.checkpoint(),
            snapshot: snapshot.clone(),
            tokens: self.tokens.clone(),
            recovery_rows: self.recovery_rows.clone(),
            activity_history: self.activity_history.clone(),
            next_ephemeral_index: self.next_ephemeral_index,
            used_ephemeral_addresses: self.used_ephemeral_addresses.clone(),
            consumed_quote_hashes: self.consumed_quote_hashes.clone(),
            ephemeral_vaults: self.ephemeral_vaults.clone(),
            cached_pool_stats: self.cached_pool_stats.clone(),
            lean_pcs_submissions: self.lean_pcs_submissions.clone(),
            pq_key_reservations: self.pq_key_reservations.clone(),
            recovery_complete: self.recovery_complete,
        })
    }

    fn persist_metadata_if_saved(&self) -> Result<(), Failure> {
        if let Some(snap) = &self.last_snapshot {
            self.save_state(snap)?;
        } else if let Some(mut saved) = self.state.load()? {
            saved.recovery_rows = self.recovery_rows.clone();
            saved.activity_history = self.activity_history.clone();
            saved.next_ephemeral_index = self.next_ephemeral_index;
            saved.used_ephemeral_addresses = self.used_ephemeral_addresses.clone();
            saved.consumed_quote_hashes = self.consumed_quote_hashes.clone();
            saved.ephemeral_vaults = self.ephemeral_vaults.clone();
            saved.cached_pool_stats = self.cached_pool_stats.clone();
            saved.lean_pcs_submissions = self.lean_pcs_submissions.clone();
            saved.pq_key_reservations = self.pq_key_reservations.clone();
            saved.recovery_complete = self.recovery_complete;
            self.state.save(&saved)?;
        }
        Ok(())
    }

    fn record_action_activity(
        &mut self,
        action: &Action,
        fee_units_str: &str,
        tx_hash: &str,
        mode: BroadcastMode,
    ) {
        let (kind, token_opt, amt_str, counterparty) = match action {
            Action::Deposit { token, amount } => {
                ("shield", token.as_deref(), amount.as_str(), "Shielded pool")
            }
            Action::Send { token, amount, to } => (
                "privateTransfer",
                token.as_deref(),
                amount.as_str(),
                to.as_str(),
            ),
            Action::Withdraw { token, amount, to } => {
                ("unshield", token.as_deref(), amount.as_str(), to.as_str())
            }
        };
        let (sym, dec) = self.token_symbol_and_decimals(token_opt);
        let amt = amt_str.parse::<u128>().unwrap_or(0);
        let fee = fee_units_str.parse::<u128>().unwrap_or(0);
        let now = unix_now() as i64;
        self.activity_history.push(ActivityEntry {
            id: format!("act-{now}-{}", self.activity_history.len()),
            kind: kind.to_owned(),
            token_symbol: sym,
            amount_decimal: format_units_decimal(amt, dec),
            fee_decimal: format_units_decimal(fee, dec),
            status: "confirmed".to_owned(),
            timestamp_unix: now,
            tx_hash: tx_hash.to_owned(),
            counterparty_label: counterparty.to_owned(),
            broadcast_mode: mode,
        });
    }

    fn token_symbol_and_decimals(&self, token_hex: Option<&str>) -> (String, u8) {
        let Some(raw) = token_hex else {
            return ("ETH".to_owned(), 18);
        };
        if let Ok(addr) = raw.parse::<Address>() {
            if addr == self.network.usdc() {
                return ("USDC".to_owned(), 6);
            }
            if addr == self.network.config().wrapped_base_token {
                return ("WETH".to_owned(), 18);
            }
            if let Some(meta) = self.tokens.get(&addr) {
                return (meta.symbol.clone(), meta.decimals);
            }
        }
        ("USDC".to_owned(), 6)
    }

    // MARK: - Phase 2 Read Models

    async fn pool_stats(&mut self) -> Result<crate::protocol::PoolStatsSnapshot, Failure> {
        let now = unix_now() as i64;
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
                &self.activity_history,
            )
            .await;
            self.cached_pool_stats = Some(scanned.clone());
            let _ = self.persist_metadata_if_saved();
            return Ok(scanned);
        }
        if let Some(cached) = &self.cached_pool_stats {
            return Ok(cached.clone());
        }
        Ok(phase2_views::build_pool_stats(
            self.network.chain_id(),
            now,
            &self.activity_history,
        ))
    }

    async fn notes_and_utxos(&mut self) -> crate::protocol::NotesSnapshot {
        let addr = self.keys.railgun.address();
        let unspent = self.railgun.notes(addr).await;
        let spent = self.railgun.spent_notes(addr);
        phase2_views::build_notes_snapshot(
            self.network.chain_id(),
            self.railgun.synced_block(),
            unix_now() as i64,
            &unspent,
            &spent,
            self.last_snapshot.as_ref(),
            &self.tokens,
            &self.recovery_rows,
        )
    }

    fn activity_history(&self) -> crate::protocol::ActivitySnapshot {
        phase2_views::build_activity_snapshot(
            self.network.chain_id(),
            unix_now() as i64,
            &self.activity_history,
        )
    }

    // MARK: - Phase 3 Verified Private Swaps & 1-Click Private AI Funding

    async fn read_chainlink_feeds(
        &self,
    ) -> Result<
        (
            broadcast::ChainlinkReading,
            broadcast::ChainlinkReading,
            i64,
        ),
        Failure,
    > {
        let block = self.rpc.block_number().await?;
        let block_ts = self.rpc.block_timestamp(block).await?;
        let at = BlockId::number(block);
        let feeds = self.network.oracle_feeds();
        let eth_feed = feeds.eth_usd.ok_or_else(|| {
            Failure::new(
                Code::Rejected,
                "No Chainlink ETH/USD oracle is configured for this chain.",
                "chainlink eth",
            )
        })?;
        let eth_reading =
            broadcast::read_chainlink_round(&self.rpc, eth_feed, block_ts, feeds.max_age_secs, at)
                .await?;
        let usdc_reading = if let Some(usdc_feed) = feeds.usdc_usd {
            broadcast::read_chainlink_round(&self.rpc, usdc_feed, block_ts, feeds.max_age_secs, at)
                .await?
        } else {
            broadcast::ChainlinkReading {
                feed: eth_feed,
                answer: U256::from(100_000_000u64),
                decimals: 8,
                updated_at: eth_reading.updated_at,
                round_id: eth_reading.round_id,
            }
        };
        Ok((eth_reading, usdc_reading, block_ts as i64))
    }

    async fn private_swap_quote(
        &mut self,
        req: &PrivateSwapQuoteRequest,
    ) -> Result<PrivateSwapQuote, Failure> {
        self.sender()?;
        if !self.network.is_test() && req.source_chain_id != self.network.chain_id() {
            return Err(Failure::new(
                Code::Rejected,
                "The requested swap source chain does not match the active wallet network.",
                "swap source chain",
            ));
        }
        if req.max_slippage_bps == 0 || req.max_slippage_bps > HARD_MAX_SLIPPAGE_BPS {
            return Err(Failure::new(
                Code::Rejected,
                "Requested slippage exceeds the 3.00% safety ceiling.",
                "swap slippage",
            ));
        }
        if let Some(recipient) = &req.recipient_address
            && hex_address(recipient).is_none()
        {
            return Err(Failure::new(
                Code::InvalidAddress,
                "That recipient address is not a valid EIP-55 Ethereum address.",
                "swap recipient",
            ));
        }
        let sell_e8 = parse_decimal_to_units(&req.sell_amount_decimal, 8)?;
        if sell_e8 == 0 {
            return Err(Failure::new(
                Code::InvalidAmount,
                "The amount must be more than zero.",
                "swap amount",
            ));
        }

        self.rpc.check_chain(self.network.chain_id()).await?;
        let (eth_reading, usdc_reading, now_unix) = self.read_chainlink_feeds().await?;
        let (rate_e8, pair_label, feed_addr) = compute_pair_rate_e8(
            &req.sell_token_symbol,
            &req.buy_token_symbol,
            &eth_reading,
            &usdc_reading,
        )?;

        let rail = req
            .preferred_rail
            .as_deref()
            .map(str::to_ascii_lowercase)
            .filter(|r| matches!(r.as_str(), "cow" | "across" | "cctp" | "direct"))
            .unwrap_or_else(|| {
                if req.source_chain_id == req.destination_chain_id {
                    "cow".to_owned()
                } else {
                    "across".to_owned()
                }
            });
        let circuit_id = random_id("cloak-swap")?;
        let quote_id = random_id("swap-q")?;

        let mut across_meta: Option<AcrossQuoteMeta> = None;
        let (expected_buy_dec, fee_dec, price_impact_bps, router_addr, buy_precision_dec) =
            if let Some(swap_url) = self
                .network
                .test_chain()
                .and_then(|t| t.swap_url.as_deref())
            {
                let ext = phase3_swap_ai::fetch_external_swap_quote(
                    swap_url,
                    &circuit_id,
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
                (
                    ext.expected_buy_amount_decimal,
                    ext.fee_decimal,
                    ext.price_impact_bps,
                    ext.router_address,
                    8u8,
                )
            } else if rail == "cow" && real_rails::cow_api_base(req.source_chain_id).is_some() {
                let (sell_addr, sell_dec) = self.resolve_token_by_symbol_or_addr(
                    &req.sell_token_symbol,
                    req.sell_token_address.as_deref(),
                )?;
                let (buy_addr, buy_dec) = self.resolve_token_by_symbol_or_addr(
                    &req.buy_token_symbol,
                    req.buy_token_address.as_deref(),
                )?;
                let sell_units = parse_decimal_to_units(&req.sell_amount_decimal, sell_dec)?;
                // Quote using post-RAILGUN-unshield net amount (0.25% pool unshield fee) so the
                // resulting `min_buy_amount` remains fillable when the ephemeral signer executes.
                let net_sell_units =
                    sell_units.saturating_sub(sell_units.saturating_mul(25) / 10_000);
                // Use a throwaway random preview address so quoting never reveals the wallet's
                // deterministic HD ephemeral address to the CoW orderbook API.
                let preview_addr = PrivateKeySigner::random().address();
                let receiver = req
                    .recipient_address
                    .as_deref()
                    .and_then(hex_address)
                    .unwrap_or(preview_addr);
                let cow = real_rails::fetch_cow_quote(
                    req.source_chain_id,
                    &circuit_id,
                    preview_addr,
                    receiver,
                    sell_addr,
                    buy_addr,
                    net_sell_units,
                )
                .await?;
                let buy_units = cow.quote.buy_amount.parse::<u128>().unwrap_or(0);
                let fee_units = cow.quote.fee_amount.parse::<u128>().unwrap_or(0);
                (
                    format_units_decimal(buy_units, buy_dec),
                    format_units_decimal(fee_units, sell_dec),
                    10,
                    real_rails::COW_VAULT_RELAYER.to_checksum(None),
                    buy_dec,
                )
            } else if rail == "across"
                && let Some(spoke_pool) = real_rails::across_spoke_pool(req.source_chain_id)
            {
                if !same_bridge_asset(&req.sell_token_symbol, &req.buy_token_symbol) {
                    return Err(Failure::invalid_request(
                        "Across v3 bridges like-for-like assets (e.g. USDC -> USDC or ETH -> ETH). Swap on the source chain first.",
                        "across cross-asset",
                    ));
                }
                let (sell_addr, sell_dec) = self.resolve_token_by_symbol_or_addr(
                    &req.sell_token_symbol,
                    req.sell_token_address.as_deref(),
                )?;
                let (buy_addr, buy_dec) = resolve_destination_chain_token(
                    req.destination_chain_id,
                    &req.buy_token_symbol,
                    req.buy_token_address.as_deref(),
                )?;
                let sell_units = parse_decimal_to_units(&req.sell_amount_decimal, sell_dec)?;
                let net_sell_units =
                    sell_units.saturating_sub(sell_units.saturating_mul(25) / 10_000);
                let across = real_rails::fetch_across_suggested_fees(
                    &circuit_id,
                    req.source_chain_id,
                    req.destination_chain_id,
                    sell_addr,
                    buy_addr,
                    net_sell_units,
                )
                .await?;
                let relay_fee = across.total_relay_fee.total.parse::<u128>().unwrap_or(0);
                let output_units = net_sell_units.saturating_sub(relay_fee);
                let quote_timestamp = across
                    .timestamp
                    .parse::<u32>()
                    .unwrap_or_else(|_| u32::try_from(now_unix).unwrap_or(0));
                let fill_deadline = across.fill_deadline.parse::<u32>().unwrap_or_else(|_| {
                    u32::try_from(now_unix.saturating_add(21_600)).unwrap_or(u32::MAX)
                });
                let exclusive_relayer = across
                    .exclusive_relayer
                    .as_deref()
                    .and_then(hex_address)
                    .unwrap_or(Address::ZERO);
                across_meta = Some(AcrossQuoteMeta {
                    output_token: buy_addr,
                    output_decimals: buy_dec,
                    quote_timestamp,
                    fill_deadline,
                    exclusive_relayer,
                    exclusivity_deadline: across.exclusivity_deadline.unwrap_or(0),
                });
                (
                    format_units_decimal(output_units, buy_dec),
                    format_units_decimal(relay_fee, sell_dec),
                    10,
                    spoke_pool.to_checksum(None),
                    buy_dec,
                )
            } else {
                // Compute conservative quote anchored directly to the live Chainlink rate (0.30% fee).
                let fee_e8 = sell_e8.saturating_mul(30).div_ceil(10_000);
                let net_sell_e8 = sell_e8.saturating_sub(fee_e8);
                let expected_e8 = net_sell_e8.saturating_mul(rate_e8) / 100_000_000;
                let router = self
                    .network
                    .test_chain()
                    .and_then(|t| t.swap_router)
                    .or_else(|| real_rails::across_spoke_pool(req.source_chain_id))
                    .unwrap_or(chains::COW_VAULT_RELAYER)
                    .to_checksum(None);
                (
                    format_units_decimal(expected_e8, 8),
                    format_units_decimal(fee_e8, 8),
                    10,
                    router,
                    8u8,
                )
            };

        let expected_units = parse_decimal_to_units(&expected_buy_dec, buy_precision_dec)?;
        let min_buy_units =
            expected_units.saturating_mul(10_000 - u128::from(req.max_slippage_bps)) / 10_000;
        let oracle_reading = if feed_addr == usdc_reading.feed {
            &usdc_reading
        } else {
            &eth_reading
        };
        let oracle = ChainlinkOracleReference {
            feed_address: feed_addr.to_checksum(None),
            pair_label,
            reference_rate_decimal: format_units_decimal(rate_e8, 8),
            updated_at_unix: oracle_reading.updated_at as i64,
            heartbeat_seconds: self.network.oracle_feeds().max_age_secs as i64,
            round_id: Some(oracle_reading.round_id.to_string()),
        };

        let mut quote = PrivateSwapQuote {
            quote_id: quote_id.clone(),
            rail,
            source_chain_id: req.source_chain_id,
            destination_chain_id: req.destination_chain_id,
            sell_token_symbol: req.sell_token_symbol.to_uppercase(),
            sell_token_address: req.sell_token_address.clone(),
            buy_token_symbol: req.buy_token_symbol.to_uppercase(),
            buy_token_address: across_meta
                .as_ref()
                .map(|m| m.output_token.to_checksum(None))
                .or_else(|| req.buy_token_address.clone()),
            sell_amount_decimal: req.sell_amount_decimal.trim().to_owned(),
            expected_buy_amount_decimal: expected_buy_dec,
            min_buy_amount_decimal: format_units_decimal(min_buy_units, buy_precision_dec),
            fee_decimal: fee_dec,
            slippage_bps: req.max_slippage_bps,
            price_impact_bps,
            chainlink_oracle: oracle,
            isolated_tor_circuit_id: Some(circuit_id),
            router_address: Some(router_addr),
            recipient_address: req.recipient_address.clone(),
            expires_at_unix: now_unix.saturating_add(QUOTE_LIFETIME_SECS),
            exact_quote_sha256: String::new(),
        };
        quote.exact_quote_sha256 = compute_swap_quote_sha256(&quote);
        verify_swap_quote(req, &quote, now_unix, &self.consumed_quote_hashes)?;
        if let Some(meta) = across_meta {
            self.pending_across_quotes.insert(quote_id.clone(), meta);
        }
        self.pending_swap_quotes.insert(quote_id, quote.clone());
        Ok(quote)
    }

    async fn private_swap_execute(
        &mut self,
        req: &PrivateSwapExecuteRequest,
        report: &Report,
    ) -> Result<PrivateSwapExecuteResponse, Failure> {
        self.sender()?;
        let quote = self
            .pending_swap_quotes
            .get(&req.quote_id)
            .cloned()
            .ok_or_else(|| {
                Failure::new(
                    Code::Rejected,
                    "That swap quote is missing or already consumed. Request a fresh quote.",
                    "swap missing",
                )
            })?;
        self.rpc.check_chain(self.network.chain_id()).await?;
        let block = self.rpc.block_number().await?;
        let now_unix = self.rpc.block_timestamp(block).await? as i64;
        verify_swap_execute(req, &quote, now_unix, &self.consumed_quote_hashes)?;

        // Validate all execution preconditions BEFORE consuming the single-use quote
        // so static validation or mainnet-gate errors never burn the quote prematurely.
        let router_str = quote.router_address.as_deref().ok_or_else(|| {
            Failure::new(
                Code::Rejected,
                "Swap quote has no router address.",
                "swap router",
            )
        })?;
        let router = hex_address(router_str).ok_or_else(|| {
            Failure::new(
                Code::InvalidAddress,
                "Swap router address is invalid.",
                "swap router",
            )
        })?;
        let (sell_token_addr, sell_decimals) = self.resolve_swap_sell_token(&quote)?;
        let sell_units = parse_decimal_to_units(&quote.sell_amount_decimal, sell_decimals)?;
        if !self.network.is_test() {
            if !real_rails::execution_allowed_on_chain(self.network.chain_id()) {
                return Err(Failure::new(
                    Code::Rejected,
                    "Live mainnet private swap execution fails closed unless CLOAK_SHIELDED_MAINNET_EXECUTE=1 is set.",
                    "swap mainnet gate",
                ));
            }
            if quote.source_chain_id != self.network.chain_id() {
                return Err(Failure::new(
                    Code::Rejected,
                    "Swap quote source chain does not match the active wallet network.",
                    "swap source chain",
                ));
            }
            // Fail closed BEFORE consuming quote or unshielding: live non-testchain swaps must
            // NEVER fall back to broadcasting from the user's main public EOA or strand an
            // unfunded zero-ETH ephemeral EOA that cannot submit ERC-20 approve/depositV3.
            return Err(Failure::new(
                Code::Rejected,
                "Live-chain private swaps require an atomic RelayAdapt / gasless broadcaster rail; refusing to leak your main public EOA or strand an unfunded ephemeral signer.",
                "swap gasless rail required",
            ));
        }

        // Single-use consumption persisted BEFORE broadcast so replay is impossible even after crash.
        self.pending_swap_quotes.remove(&req.quote_id);
        let across_meta = self.pending_across_quotes.remove(&req.quote_id);
        self.consumed_quote_hashes
            .push(quote.exact_quote_sha256.clone());
        self.persist_metadata_if_saved()?;

        let circuit_id = quote
            .isolated_tor_circuit_id
            .clone()
            .unwrap_or_else(|| "swap-isolated".to_owned());

        let (tx_hash, mode) = if self.network.is_test() {
            let (hash, mode) = self
                .execute_testchain_unshield(sell_token_addr, sell_units, router, report)
                .await?;
            if let Some(swap_url) = self
                .network
                .test_chain()
                .and_then(|t| t.swap_url.as_deref())
            {
                let execute_url = format!("{}/execute", swap_url.trim_end_matches('/'));
                let recipient = quote.recipient_address.as_deref().unwrap_or(router_str);
                let _settled = phase3_swap_ai::post_isolated_swap_execute(
                    &execute_url,
                    &circuit_id,
                    &ExternalSwapExecutePayload {
                        quote_id: &quote.quote_id,
                        exact_quote_sha256: &quote.exact_quote_sha256,
                        tx_hash: &hash,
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
            (hash, mode)
        } else {
            self.execute_live_protocol_swap(
                &quote,
                across_meta.as_ref(),
                sell_token_addr,
                sell_units,
                &circuit_id,
                now_unix,
                report,
            )
            .await?
        };

        self.activity_history.push(ActivityEntry {
            id: format!("swap-{now_unix}-{}", self.activity_history.len()),
            kind: "privateTransfer".to_owned(),
            token_symbol: quote.sell_token_symbol.clone(),
            amount_decimal: quote.sell_amount_decimal.clone(),
            fee_decimal: quote.fee_decimal.clone(),
            status: "confirmed".to_owned(),
            timestamp_unix: now_unix,
            tx_hash: tx_hash.clone(),
            counterparty_label: format!(
                "{} ({} -> {})",
                quote.rail, quote.sell_token_symbol, quote.buy_token_symbol
            ),
            broadcast_mode: mode,
        });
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
        let signer = self.sender()?;
        let main_eoa = signer.address();
        if !self.network.is_test() && req.source_chain_id != self.network.chain_id() {
            return Err(Failure::new(
                Code::Rejected,
                "The requested funding source chain does not match the active wallet network.",
                "ai source chain",
            ));
        }
        if !req.require_isolated_tor_circuit {
            return Err(Failure::new(
                Code::Rejected,
                "Private AI funding requires an isolated Tor circuit.",
                "ai tor required",
            ));
        }
        if req.max_slippage_bps == 0 || req.max_slippage_bps > HARD_MAX_SLIPPAGE_BPS {
            return Err(Failure::new(
                Code::Rejected,
                "Requested slippage exceeds the 3.00% safety ceiling.",
                "ai slippage",
            ));
        }
        let (canonical_target, dest_chain_id, dest_symbol, rail) =
            normalize_ai_target(&req.target)?;
        let src_e8 = parse_decimal_to_units(&req.source_amount_decimal, 8)?;
        if src_e8 == 0 {
            return Err(Failure::new(
                Code::InvalidAmount,
                "The amount must be more than zero.",
                "ai amount",
            ));
        }

        let destination_deposit_address = if let Some(raw_dest) = req
            .destination_deposit_address
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let parsed = hex_address(raw_dest).ok_or_else(|| {
                Failure::new(
                    Code::InvalidAddress,
                    "That AI provider destination address is not a valid EIP-55 Ethereum address.",
                    "ai destination",
                )
            })?;
            if parsed == main_eoa {
                return Err(Failure::new(
                    Code::Rejected,
                    "AI provider destination address cannot equal your main public wallet address.",
                    "ai destination eoa",
                ));
            }
            Some(parsed.to_checksum(None))
        } else {
            None
        };

        // Derive the next monotonic single-use ephemeral HD address strictly disjoint from main EOA
        // and never previously used.
        let mut idx = self.next_ephemeral_index;
        let fresh_addr = loop {
            let candidate = self
                .keys
                .derive_ephemeral_signer(idx)
                .ok_or_else(|| Failure::internal("ephemeral hd"))?
                .address();
            let lower = format!("{candidate:#x}");
            if candidate != main_eoa
                && destination_deposit_address.as_deref().and_then(hex_address) != Some(candidate)
                && !self
                    .used_ephemeral_addresses
                    .iter()
                    .any(|u| u.eq_ignore_ascii_case(&lower))
            {
                break candidate;
            }
            idx = idx
                .checked_add(1)
                .ok_or_else(|| Failure::internal("ephemeral index overflow"))?;
        };

        self.rpc.check_chain(self.network.chain_id()).await?;
        let (eth_reading, usdc_reading, now_unix) = self.read_chainlink_feeds().await?;
        let (rate_e8, pair_label, feed_addr) = compute_pair_rate_e8(
            &req.source_token_symbol,
            dest_symbol,
            &eth_reading,
            &usdc_reading,
        )?;
        let eth_usd_e8: u128 = eth_reading.answer.try_into().unwrap_or(0);
        let usdc_usd_e8: u128 = usdc_reading.answer.try_into().unwrap_or(100_000_000);

        // 0.25% protocol unshield fee + 0.25% bridge/relayer buffer (capped well below 15% ceiling).
        let fee_e8 = src_e8.saturating_mul(50).div_ceil(10_000);
        let fee_ratio_bps = fee_e8.saturating_mul(10_000) / src_e8;
        if fee_ratio_bps > u128::from(HARD_MAX_FEE_RATIO_BPS) {
            return Err(Failure::new(
                Code::Rejected,
                "Total funding fee exceeds the 15.00% safety ceiling.",
                "ai fee ceiling",
            ));
        }
        let net_src_e8 = src_e8.saturating_sub(fee_e8);
        let expected_dest_e8 = net_src_e8.saturating_mul(rate_e8) / 100_000_000;
        let min_received_e8 =
            expected_dest_e8.saturating_mul(10_000 - u128::from(req.max_slippage_bps)) / 10_000;

        let estimated_usd_e8 = if dest_symbol == "ETH" {
            expected_dest_e8.saturating_mul(eth_usd_e8) / 100_000_000
        } else {
            expected_dest_e8.saturating_mul(usdc_usd_e8) / 100_000_000
        };

        let oracle_reading = if feed_addr == usdc_reading.feed {
            &usdc_reading
        } else {
            &eth_reading
        };
        let rate_str = format_units_decimal(rate_e8, 8);
        let oracle = ChainlinkOracleReference {
            feed_address: feed_addr.to_checksum(None),
            pair_label,
            reference_rate_decimal: rate_str.clone(),
            updated_at_unix: oracle_reading.updated_at as i64,
            heartbeat_seconds: self.network.oracle_feeds().max_age_secs as i64,
            round_id: Some(oracle_reading.round_id.to_string()),
        };

        let quote_id = random_id("ai-fund-q")?;
        let circuit_id = random_id("cloak-ai-fund")?;
        let route_summary = if let Some(ref dest) = destination_deposit_address {
            format!(
                "Shielded {} -> {} -> fresh ephemeral #{idx} -> provider deposit {}",
                req.source_token_symbol.to_uppercase(),
                rail,
                dest
            )
        } else {
            format!(
                "Shielded {} -> {} -> fresh one-time {} ephemeral address (index #{idx})",
                req.source_token_symbol.to_uppercase(),
                rail,
                dest_symbol
            )
        };

        let mut quote = PrivateAIFundingQuote {
            quote_id: quote_id.clone(),
            target: canonical_target.to_owned(),
            source_chain_id: req.source_chain_id,
            destination_chain_id: dest_chain_id,
            source_token_symbol: req.source_token_symbol.to_uppercase(),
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
        let signer = self.sender()?;
        let main_eoa = signer.address();
        let quote = self
            .pending_ai_fund_quotes
            .get(&req.quote_id)
            .cloned()
            .ok_or_else(|| {
                Failure::new(
                    Code::Rejected,
                    "That Private AI funding quote is missing or already consumed.",
                    "ai missing",
                )
            })?;
        self.rpc.check_chain(self.network.chain_id()).await?;
        let block = self.rpc.block_number().await?;
        let now_unix = self.rpc.block_timestamp(block).await? as i64;

        let ephemeral = verify_ai_fund_execute(
            req,
            &quote,
            Some(main_eoa),
            &self.used_ephemeral_addresses,
            &self.consumed_quote_hashes,
            now_unix,
        )?;

        // Validate ALL execution preconditions BEFORE consuming the quote or burning
        // the monotonic ephemeral index so rejected requests never waste quotes/indices.
        let (src_token_addr, src_decimals) = self.resolve_token_by_symbol_or_addr(
            &quote.source_token_symbol,
            quote.source_token_address.as_deref(),
        )?;
        let src_units = parse_decimal_to_units(&quote.source_amount_decimal, src_decimals)?;
        if !self.network.is_test() {
            if !real_rails::execution_allowed_on_chain(self.network.chain_id()) {
                return Err(Failure::new(
                    Code::Rejected,
                    "Live mainnet Private AI funding execution fails closed unless CLOAK_SHIELDED_MAINNET_EXECUTE=1 is set.",
                    "ai mainnet gate",
                ));
            }
            if quote.destination_chain_id != self.network.chain_id() {
                return Err(Failure::new(
                    Code::Rejected,
                    "Cross-chain live Private AI funding requires an atomic bridge rail; refusing to unshield on the wrong chain.",
                    "ai cross-chain bridge required",
                ));
            }
            return Err(Failure::new(
                Code::Rejected,
                "Live-chain Private AI funding requires a gasless broadcaster/relayer rail; refusing to broadcast from your main public EOA.",
                "ai gasless rail required",
            ));
        }

        // Permanently consume quote & burn ephemeral index BEFORE broadcasting so neither
        // can ever be replayed or reused across crashes or restarts!
        self.pending_ai_fund_quotes.remove(&req.quote_id);
        self.used_ephemeral_addresses
            .push(format!("{ephemeral:#x}"));
        self.next_ephemeral_index = self
            .next_ephemeral_index
            .max(quote.address_index.saturating_add(1));
        self.consumed_quote_hashes
            .push(quote.exact_quote_sha256.clone());
        self.persist_metadata_if_saved()?;

        let (tx_hash, mode, credit_url_opt) = {
            let (hash, mode) = self
                .execute_testchain_unshield(src_token_addr, src_units, ephemeral, report)
                .await?;
            let credit_url = self
                .network
                .test_chain()
                .and_then(|t| t.ai_fund_url.as_deref())
                .map(|ai_url| format!("{}/credit", ai_url.trim_end_matches('/')));
            (hash, mode, credit_url)
        };

        // Persist the funded EphemeralVaultRecord IMMEDIATELY after on-chain unshield
        // (and BEFORE any external `/credit` settlement notice or Hop-2 forward) so a
        // mid-flight network/Tor drop can NEVER strand real on-chain funds out of `ephemeral_vaults`.
        let vault_idx = self.ephemeral_vaults.len();
        self.ephemeral_vaults.push(EphemeralVaultRecord {
            address_index: quote.address_index,
            ephemeral_address: quote.fresh_ephemeral_address.clone(),
            target: quote.target.clone(),
            destination_chain_id: quote.destination_chain_id,
            token_symbol: quote.source_token_symbol.clone(),
            funded_amount_decimal: quote.source_amount_decimal.clone(),
            quote_sha256: quote.exact_quote_sha256.clone(),
            funding_tx_hash: tx_hash.clone(),
            destination_deposit_address: quote.destination_deposit_address.clone(),
            activation_tx_hash: None,
            activation_status: Some("funded_ephemeral_only".to_owned()),
            created_at_unix: now_unix,
            status: "funded".to_owned(),
            sweep_tx_hash: None,
        });
        let _ = self.persist_metadata_if_saved();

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
            if let Some(vault) = self.ephemeral_vaults.get_mut(vault_idx) {
                vault.activation_status = Some("credit_notice_failed".to_owned());
            }
            let _ = self.persist_metadata_if_saved();
            return Err(err);
        }

        // Hop 2: When a verified provider deposit/escrow address is bound to the quote,
        // re-derive the single-use ephemeral HD signer in RAM and forward the exact arrived
        // balance from `ephemeral -> destinationDepositAddress` (verified via `eth_simulateV1`).
        // Main public EOA stays completely untouched (`nonce == 0`). If Hop 2 is omitted or
        // cannot obtain gas, funds remain safely in the ephemeral vault sweepable to `0zk`.
        let (activation_tx_hash, activation_status, vault_status) = if let Some(dest_str) =
            quote.destination_deposit_address.as_deref()
            && let Some(dest_addr) = hex_address(dest_str)
        {
            match self
                .execute_ai_hop2_activation(
                    quote.address_index,
                    ephemeral,
                    dest_addr,
                    src_token_addr,
                    report,
                )
                .await
            {
                Ok(act_hash) => (
                    Some(act_hash),
                    "activated".to_owned(),
                    "activated".to_owned(),
                ),
                Err(err) => {
                    eprintln!(
                        "cloak-wallet: Hop-2 AI activation deferred ({}): funds remain recoverable in ephemeral vault #{}",
                        err.place, quote.address_index
                    );
                    (
                        None,
                        "funded_ephemeral_only".to_owned(),
                        "funded".to_owned(),
                    )
                }
            }
        } else {
            (
                None,
                "funded_ephemeral_only".to_owned(),
                "funded".to_owned(),
            )
        };

        if let Some(vault) = self.ephemeral_vaults.get_mut(vault_idx) {
            vault.activation_tx_hash = activation_tx_hash.clone();
            vault.activation_status = Some(activation_status.clone());
            vault.status = vault_status;
        }
        self.activity_history.push(ActivityEntry {
            id: format!("aifund-{now_unix}-{}", self.activity_history.len()),
            kind: "privateAiFund".to_owned(),
            token_symbol: quote.source_token_symbol.clone(),
            amount_decimal: quote.source_amount_decimal.clone(),
            fee_decimal: quote.fee_decimal.clone(),
            status: "confirmed".to_owned(),
            timestamp_unix: now_unix,
            tx_hash: activation_tx_hash
                .clone()
                .unwrap_or_else(|| tx_hash.clone()),
            counterparty_label: if let Some(ref dest) = quote.destination_deposit_address {
                format!(
                    "{} ({} -> {})",
                    quote.target, quote.fresh_ephemeral_address, dest
                )
            } else {
                format!("{} ({})", quote.target, quote.fresh_ephemeral_address)
            },
            broadcast_mode: mode,
        });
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

    async fn ephemeral_vaults(&self) -> Result<EphemeralVaultsResponse, Failure> {
        let usdc = self.network.usdc();
        let weth = self.network.config().wrapped_base_token;
        let at = BlockId::latest();
        let mut out = Vec::with_capacity(self.ephemeral_vaults.len());
        for record in &self.ephemeral_vaults {
            // Privacy hardening: do NOT poll RPC for already-swept vaults or vaults belonging
            // to a different destination chain on live networks (avoids batching historical
            // ephemeral addresses into one RPC session).
            let should_poll = record.status != "swept"
                && (self.network.is_test()
                    || record.destination_chain_id == self.network.chain_id());
            let (live_usdc, live_eth) =
                if should_poll && let Ok(addr) = record.ephemeral_address.parse::<Address>() {
                    let usdc_bal = self
                        .rpc
                        .read_required(usdc, Erc20::balanceOfCall { owner: addr }, at)
                        .await
                        .ok()
                        .and_then(|v| u128::try_from(v).ok())
                        .unwrap_or(0);
                    let weth_bal = self
                        .rpc
                        .read_required(weth, Erc20::balanceOfCall { owner: addr }, at)
                        .await
                        .ok()
                        .and_then(|v| u128::try_from(v).ok())
                        .unwrap_or(0);
                    let eth_bal = self
                        .rpc
                        .eth_balance(addr, at)
                        .await
                        .ok()
                        .and_then(|v| u128::try_from(v).ok())
                        .unwrap_or(0);
                    (
                        format_units_decimal(usdc_bal, 6),
                        format_units_decimal(eth_bal.saturating_add(weth_bal), 18),
                    )
                } else {
                    ("0".to_owned(), "0".to_owned())
                };
            out.push(EphemeralVaultStatus {
                address_index: record.address_index,
                ephemeral_address: record.ephemeral_address.clone(),
                target: record.target.clone(),
                destination_chain_id: record.destination_chain_id,
                token_symbol: record.token_symbol.clone(),
                funded_amount_decimal: record.funded_amount_decimal.clone(),
                live_usdc_decimal: live_usdc,
                live_eth_decimal: live_eth,
                funding_tx_hash: record.funding_tx_hash.clone(),
                destination_deposit_address: record.destination_deposit_address.clone(),
                activation_tx_hash: record.activation_tx_hash.clone(),
                activation_status: record.activation_status.clone(),
                created_at_unix: record.created_at_unix,
                status: record.status.clone(),
                sweep_tx_hash: record.sweep_tx_hash.clone(),
            });
        }
        Ok(EphemeralVaultsResponse { vaults: out })
    }

    /// Sweeps any leftover or interrupted ERC-20 / ETH balance from a one-time
    /// Private AI ephemeral HD address STRICTLY back into this wallet's own
    /// RAILGUN `0zk` shielded pool — NEVER to the user's main public EOA.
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
        if ephemeral_addr == main_eoa {
            return Err(Failure::new(
                Code::Rejected,
                "Refused sweep: derived address collides with main public EOA.",
                "sweep eoa collision",
            ));
        }

        self.rpc.check_chain(self.network.chain_id()).await?;
        let usdc = self.network.usdc();
        let weth = self.network.config().wrapped_base_token;
        let at = BlockId::latest();
        let usdc_units: u128 = self
            .rpc
            .read_required(
                usdc,
                Erc20::balanceOfCall {
                    owner: ephemeral_addr,
                },
                at,
            )
            .await?
            .try_into()
            .unwrap_or(0);
        let weth_units: u128 = self
            .rpc
            .read_required(
                weth,
                Erc20::balanceOfCall {
                    owner: ephemeral_addr,
                },
                at,
            )
            .await
            .ok()
            .and_then(|v| u128::try_from(v).ok())
            .unwrap_or(0);
        let eth_units: u128 = self
            .rpc
            .eth_balance(ephemeral_addr, at)
            .await?
            .try_into()
            .unwrap_or(0);

        const ETH_DUST_RESERVE: u128 = 3_000_000_000_000_000;
        let mut sponsored_sweep_gas = false;
        let (swept_token_symbol, swept_amount_decimal, txs) = if usdc_units > 0 {
            // If the ephemeral address holds USDC without ETH gas, sponsor sweep gas
            // via the neutral testchain relayer (main EOA stays completely untouched!).
            if eth_units < 5_000_000_000_000_000 {
                if let Some(ai_url) = self
                    .network
                    .test_chain()
                    .and_then(|t| t.ai_fund_url.as_deref())
                {
                    phase3_swap_ai::request_testchain_sweep_sponsor(
                        ai_url,
                        &ephemeral_addr.to_checksum(None),
                    )
                    .await?;
                    sponsored_sweep_gas = true;
                } else {
                    return Err(Failure::new(
                        Code::InsufficientFunds,
                        "That ephemeral address needs gas to re-shield ERC-20 tokens back into the pool.",
                        "sweep gas",
                    ));
                }
            }
            let txs = self
                .deposit_transactions(Some(usdc), usdc_units, ephemeral_addr)
                .await?;
            ("USDC".to_owned(), format_units_decimal(usdc_units, 6), txs)
        } else if weth_units > 0 {
            if eth_units < 5_000_000_000_000_000 {
                if let Some(ai_url) = self
                    .network
                    .test_chain()
                    .and_then(|t| t.ai_fund_url.as_deref())
                {
                    phase3_swap_ai::request_testchain_sweep_sponsor(
                        ai_url,
                        &ephemeral_addr.to_checksum(None),
                    )
                    .await?;
                    sponsored_sweep_gas = true;
                } else {
                    return Err(Failure::new(
                        Code::InsufficientFunds,
                        "That ephemeral address needs gas to re-shield WETH back into the pool.",
                        "sweep gas",
                    ));
                }
            }
            let txs = self
                .deposit_transactions(Some(weth), weth_units, ephemeral_addr)
                .await?;
            ("WETH".to_owned(), format_units_decimal(weth_units, 18), txs)
        } else if eth_units > ETH_DUST_RESERVE {
            let sweepable = eth_units.saturating_sub(ETH_DUST_RESERVE);
            let txs = self
                .deposit_transactions(None, sweepable, ephemeral_addr)
                .await?;
            ("ETH".to_owned(), format_units_decimal(sweepable, 18), txs)
        } else {
            return Err(Failure::new(
                Code::InsufficientFunds,
                "No recoverable balance remains on that ephemeral address.",
                "sweep empty",
            ));
        };

        let gas_used = chain::simulate(self.rpc.primary(), txs.clone()).await?;
        let (max_fee, priority_fee) = chain::fees(self.rpc.primary()).await?;
        let priced_txs: Vec<TransactionRequest> = txs
            .into_iter()
            .zip(gas_used)
            .map(|(tx, used)| {
                let limit = used.saturating_add(used / 4).max(21_000);
                tx.with_gas_limit(limit)
                    .with_max_fee_per_gas(max_fee)
                    .with_max_priority_fee_per_gas(priority_fee)
            })
            .collect();
        let hashes = self.submit(&ephemeral_signer, priced_txs, report).await?;
        let tx_hash = hashes.last().map(ToString::to_string).unwrap_or_default();
        let now_unix = unix_now() as i64;

        // Re-check remaining USDC, WETH, and ETH balances before marking `"swept"` so
        // multi-asset leftovers (e.g., USDC swept while WETH/ETH remains) stay recoverable.
        let rem_usdc: u128 = self
            .rpc
            .read_required(
                usdc,
                Erc20::balanceOfCall {
                    owner: ephemeral_addr,
                },
                at,
            )
            .await
            .ok()
            .and_then(|v| u128::try_from(v).ok())
            .unwrap_or(0);
        let rem_weth: u128 = self
            .rpc
            .read_required(
                weth,
                Erc20::balanceOfCall {
                    owner: ephemeral_addr,
                },
                at,
            )
            .await
            .ok()
            .and_then(|v| u128::try_from(v).ok())
            .unwrap_or(0);
        let rem_eth: u128 = self
            .rpc
            .eth_balance(ephemeral_addr, at)
            .await
            .ok()
            .and_then(|v| u128::try_from(v).ok())
            .unwrap_or(0);
        let eth_cleared =
            rem_eth <= ETH_DUST_RESERVE || (sponsored_sweep_gas && eth_units <= ETH_DUST_RESERVE);
        let all_swept = rem_usdc == 0 && rem_weth == 0 && eth_cleared;
        let new_status = if all_swept { "swept" } else { "funded" };

        if let Some(rec) = self
            .ephemeral_vaults
            .iter_mut()
            .find(|v| v.address_index == address_index)
        {
            rec.status = new_status.to_owned();
            rec.sweep_tx_hash = Some(tx_hash.clone());
        }
        self.activity_history.push(ActivityEntry {
            id: format!("sweep-{now_unix}-{}", self.activity_history.len()),
            kind: "shield".to_owned(),
            token_symbol: swept_token_symbol.clone(),
            amount_decimal: swept_amount_decimal.clone(),
            fee_decimal: "0".to_owned(),
            status: "confirmed".to_owned(),
            timestamp_unix: now_unix,
            tx_hash: tx_hash.clone(),
            counterparty_label: format!(
                "Sweep ephemeral #{address_index} ({}) -> shielded pool",
                ephemeral_addr.to_checksum(None)
            ),
            broadcast_mode: BroadcastMode::SelfEoa,
        });
        let _ = self.refresh(&quiet()).await;

        Ok(SweepEphemeralResponse {
            address_index,
            ephemeral_address: ephemeral_addr.to_checksum(None),
            swept_token_symbol,
            swept_amount_decimal,
            destination_private_address: self.keys.railgun.address().to_string(),
            tx_hash,
            status: new_status.to_owned(),
        })
    }

    /// Executes real live cryptographic, storage, artifact, RPC quorum, oracle,
    /// and ephemeral-hygiene checks inside the running sandboxed engine.
    async fn privacy_audit(&self) -> Result<PrivacyAuditReport, Failure> {
        let now_unix = unix_now() as i64;
        let (state_v2, perms_octal, opaque_ok) = self.state.audit_storage();
        let (artifacts_verified, artifacts_total, tampered_paths) =
            self.artifacts.verify_all_cached();
        let rpc_quorum_count = self.rpc.endpoint_count();
        let rpc_quorum_agreed = self.rpc.block_number().await.is_ok();

        let (chainlink_live, eth_usd_price, usdc_usd_price, oracle_age_seconds) =
            match self.read_chainlink_feeds().await {
                Ok((eth, usdc, block_ts)) => {
                    let eth_e8: u128 = eth.answer.try_into().unwrap_or(0);
                    let usdc_e8: u128 = usdc.answer.try_into().unwrap_or(0);
                    let age = block_ts.saturating_sub(eth.updated_at as i64).max(0);
                    (
                        true,
                        Some(format_units_decimal(eth_e8, eth.decimals)),
                        Some(format_units_decimal(usdc_e8, usdc.decimals)),
                        Some(age),
                    )
                }
                Err(_) => (false, None, None, None),
            };

        let mut seen = std::collections::BTreeSet::new();
        let mut reuse_count = 0usize;
        let main_lower = self
            .keys
            .public
            .as_ref()
            .map(|s| format!("{:#x}", s.address()));
        let mut eoa_collision_count = 0usize;
        for addr in &self.used_ephemeral_addresses {
            let norm = addr.to_ascii_lowercase();
            if !seen.insert(norm.clone()) {
                reuse_count += 1;
            }
            if main_lower.as_deref() == Some(norm.as_str()) {
                eoa_collision_count += 1;
            }
        }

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
            poi_posture: self.network.poi_posture().to_owned(),
            tls_resumption_disabled: true,
            ephemeral_vault_count: self.ephemeral_vaults.len(),
            ephemeral_reuse_count: reuse_count,
            main_eoa_collision_count: eoa_collision_count,
            consumed_quote_count: self.consumed_quote_hashes.len(),
            crypto_posture: Some(crate::lean_pcs::CryptoPostureDto::railgun_classical_baseline()),
            network_privacy_inventory: Some(
                crate::lean_pcs::NetworkPrivacyInventoryDto::default_cloak_inventory(),
            ),
        })
    }

    fn resolve_swap_sell_token(&self, quote: &PrivateSwapQuote) -> Result<(Address, u8), Failure> {
        self.resolve_token_by_symbol_or_addr(
            &quote.sell_token_symbol,
            quote.sell_token_address.as_deref(),
        )
    }

    fn resolve_token_by_symbol_or_addr(
        &self,
        symbol: &str,
        addr_opt: Option<&str>,
    ) -> Result<(Address, u8), Failure> {
        if let Some(raw) = addr_opt
            && let Some(addr) = hex_address(raw)
        {
            let dec = if addr == self.network.usdc() {
                6
            } else if addr == self.network.config().wrapped_base_token {
                18
            } else {
                self.tokens.get(&addr).map_or(6, |t| t.decimals)
            };
            return Ok((addr, dec));
        }
        let upper = symbol.trim().to_ascii_uppercase();
        match upper.as_str() {
            "USDC" | "USDC.E" => Ok((self.network.usdc(), 6)),
            "ETH" | "WETH" => Ok((self.network.config().wrapped_base_token, 18)),
            _ => Err(Failure::invalid_request(
                "Unsupported token symbol for shielded execution.",
                "token resolve",
            )),
        }
    }

    /// Executes a real RAILGUN Groth16 unshield on the local test chain to `recipient`
    /// (gaslessly via the local Test Broadcaster when configured so the sender EOA keeps
    /// `nonce == 0`, otherwise via self-broadcast).
    async fn execute_testchain_unshield(
        &mut self,
        token: Address,
        amount_units: u128,
        recipient: Address,
        report: &Report,
    ) -> Result<(String, BroadcastMode), Failure> {
        let dest = Destination::Public(recipient);
        let test_broadcaster = self.network.test_chain().and_then(|tc| {
            let url = tc.broadcaster_url.as_ref()?.clone();
            let addr = tc.broadcaster_address.as_ref()?.clone();
            Some((url, addr))
        });

        // Prefer gasless broadcaster on testchain when paying in USDC and balance permits.
        if let Some((b_url, b_addr)) = test_broadcaster
            && token == self.network.usdc()
        {
            let fee_units = 200_000u128; // $0.20 USDC within Chainlink $0.25 test floor
            let fee_to = private_address(&b_addr, self.network.chain_id())?;
            let fee_output = FeeOutput {
                to: fee_to,
                token,
                amount: fee_units,
            };
            report(Progress::Step {
                step: Step::Proving,
            });
            let spends = self
                .spends(token, amount_units, &dest, Some(&fee_output), None)
                .await?;
            let proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
            let (_tree, nullifiers) = extract_nullifiers(&proved.proved_operations);
            let neutral_relayer =
                Address::new([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
            let sim_tx = proved.tx_data.clone().from(neutral_relayer);
            if let Err(err) = chain::simulate(self.rpc.primary(), vec![sim_tx]).await {
                self.railgun.discard(&proved.proved_operations).await;
                return Err(err);
            }
            report(Progress::Step {
                step: Step::Sending,
            });
            let spec = BroadcasterSpec {
                url: b_url,
                railgun_address: b_addr,
                fee_token: token.to_checksum(None),
                fee_amount: fee_units.to_string(),
                max_fee_cap: "250000".to_owned(),
                fallback_broadcasters: Vec::new(),
            };
            let target_contract = proved
                .tx_data
                .to
                .and_then(|kind| kind.to().copied())
                .unwrap_or(self.network.config().railgun_smart_wallet);
            let tx_hash = match broadcast::submit_to_broadcaster(
                &spec,
                self.network.chain_id(),
                target_contract,
                &proved.tx_data,
                &nullifiers,
            )
            .await
            {
                Ok(h) => h,
                Err(err) => {
                    self.railgun.discard(&proved.proved_operations).await;
                    return Err(err);
                }
            };
            report(Progress::Step {
                step: Step::Confirming,
            });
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

        // Self-EOA fallback is ONLY allowed on the local test chain (`31337`).
        // Live networks MUST fail closed instead of leaking the user's main public EOA!
        if !self.network.is_test() {
            return Err(Failure::new(
                Code::Rejected,
                "Refusing to fall back to main public EOA broadcast on a live network.",
                "live self-eoa blocked",
            ));
        }

        // Self-EOA fallback (e.g. testchain WETH unshield or no broadcaster).
        let signer = self.sender()?;
        let owner = signer.address();
        report(Progress::Step {
            step: Step::Proving,
        });
        let spends = self.spends(token, amount_units, &dest, None, None).await?;
        let proved = self.railgun.prove(&spends, &mut rand::rng()).await?;
        let tx = proved.tx_data.from(owner);
        let outcome = self.submit(&signer, vec![tx], report).await;
        if let Err(ref err) = outcome
            && matches!(err.code, Code::Rejected | Code::Reverted)
        {
            self.railgun.discard(&proved.proved_operations).await;
        }
        let hashes = outcome?;
        Ok((
            hashes.first().map(ToString::to_string).unwrap_or_default(),
            BroadcastMode::SelfEoa,
        ))
    }

    /// Executes Hop 2 of 1-Click Private AI Funding strictly from the single-use
    /// ephemeral HD signer (`ephemeral -> destination_deposit_address`), verified via
    /// `eth_simulateV1` before broadcast so the user's main public EOA stays at `nonce == 0`.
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
            .read_required(
                token_addr,
                Erc20::balanceOfCall {
                    owner: ephemeral_addr,
                },
                at,
            )
            .await?;
        let eth_bal = self.rpc.eth_balance(ephemeral_addr, at).await?;

        let hop2_tx = if !token_bal.is_zero() {
            // Sponsor gas via neutral local relayer on testchain so main EOA stays nonce == 0.
            if eth_bal < U256::from(5_000_000_000_000_000u128) {
                if let Some(ai_url) = self
                    .network
                    .test_chain()
                    .and_then(|t| t.ai_fund_url.as_deref())
                {
                    phase3_swap_ai::request_testchain_sweep_sponsor(
                        ai_url,
                        &ephemeral_addr.to_checksum(None),
                    )
                    .await?;
                } else {
                    return Err(Failure::new(
                        Code::InsufficientFunds,
                        "Ephemeral hop address needs ETH gas for Hop 2 activation.",
                        "hop2 gas",
                    ));
                }
            }
            real_rails::build_ai_rail_activation_tx(
                ephemeral_addr,
                destination_addr,
                Some(token_addr),
                token_bal,
            )
        } else if eth_bal > U256::from(2_000_000_000_000_000u128) {
            let send_eth = eth_bal.saturating_sub(U256::from(2_000_000_000_000_000u128));
            real_rails::build_ai_rail_activation_tx(
                ephemeral_addr,
                destination_addr,
                None,
                send_eth,
            )
        } else {
            return Err(Failure::new(
                Code::InsufficientFunds,
                "No arrived balance found on ephemeral hop address.",
                "hop2 empty",
            ));
        };

        let gas_used = chain::simulate(self.rpc.primary(), vec![hop2_tx.clone()]).await?;
        let (max_fee, priority_fee) = chain::fees(self.rpc.primary()).await?;
        let limit = gas_used[0].saturating_add(gas_used[0] / 4).max(21_000);
        let priced = hop2_tx
            .with_gas_limit(limit)
            .with_max_fee_per_gas(max_fee)
            .with_max_priority_fee_per_gas(priority_fee);
        let hashes = self.submit(&ephemeral_signer, vec![priced], report).await?;
        Ok(hashes.last().map(ToString::to_string).unwrap_or_default())
    }

    /// Executes a verified live protocol swap on Sepolia (`11155111`) or explicitly opted-in
    /// mainnet (`CLOAK_SHIELDED_MAINNET_EXECUTE=1`) using canonical CoW GPv2 EIP-712 signing
    /// or Across v3 `SpokePool.depositV3` from a fresh single-use ephemeral HD signer (always
    /// recorded in `ephemeral_vaults` so any unfulfilled balance can be swept back to `0zk`).
    #[allow(clippy::too_many_arguments)]
    async fn execute_live_protocol_swap(
        &mut self,
        quote: &PrivateSwapQuote,
        across_meta: Option<&AcrossQuoteMeta>,
        sell_token_addr: Address,
        sell_units: u128,
        circuit_id: &str,
        now_unix: i64,
        report: &Report,
    ) -> Result<(String, BroadcastMode), Failure> {
        let main_eoa = self.sender()?.address();
        let mut idx = self.next_ephemeral_index;
        let ephemeral_signer = loop {
            let candidate = self
                .keys
                .derive_ephemeral_signer(idx)
                .ok_or_else(|| Failure::internal("swap ephemeral hd"))?;
            let lower = format!("{:#x}", candidate.address());
            if candidate.address() != main_eoa
                && !self
                    .used_ephemeral_addresses
                    .iter()
                    .any(|u| u.eq_ignore_ascii_case(&lower))
            {
                break candidate;
            }
            idx = idx
                .checked_add(1)
                .ok_or_else(|| Failure::internal("swap ephemeral overflow"))?;
        };
        let ephemeral_addr = ephemeral_signer.address();
        self.used_ephemeral_addresses
            .push(format!("{ephemeral_addr:#x}"));
        self.next_ephemeral_index = self.next_ephemeral_index.max(idx.saturating_add(1));

        // Hop 1: Unshield sell token from RAILGUN 0zk -> single-use ephemeral order signer.
        let (unshield_hash, mode) = self
            .execute_testchain_unshield(sell_token_addr, sell_units, ephemeral_addr, report)
            .await?;

        self.ephemeral_vaults.push(EphemeralVaultRecord {
            address_index: idx,
            ephemeral_address: ephemeral_addr.to_checksum(None),
            target: format!("swap:{}", quote.rail),
            destination_chain_id: quote.destination_chain_id,
            token_symbol: quote.sell_token_symbol.clone(),
            funded_amount_decimal: quote.sell_amount_decimal.clone(),
            quote_sha256: quote.exact_quote_sha256.clone(),
            funding_tx_hash: unshield_hash.clone(),
            destination_deposit_address: quote.recipient_address.clone(),
            activation_tx_hash: None,
            activation_status: Some("funded_ephemeral_only".to_owned()),
            created_at_unix: now_unix,
            status: "funded".to_owned(),
            sweep_tx_hash: None,
        });
        self.persist_metadata_if_saved()?;

        let (buy_token_addr, buy_decimals) = if quote.rail == "across" {
            if let Some(meta) = across_meta {
                (meta.output_token, meta.output_decimals)
            } else {
                resolve_destination_chain_token(
                    quote.destination_chain_id,
                    &quote.buy_token_symbol,
                    quote.buy_token_address.as_deref(),
                )?
            }
        } else {
            self.resolve_token_by_symbol_or_addr(
                &quote.buy_token_symbol,
                quote.buy_token_address.as_deref(),
            )?
        };
        let min_buy_units = parse_decimal_to_units(&quote.min_buy_amount_decimal, buy_decimals)?;
        let receiver = quote
            .recipient_address
            .as_deref()
            .and_then(hex_address)
            .unwrap_or(ephemeral_addr);

        // Read actual arrived ERC-20 balance after RAILGUN unshield fee.
        let arrived_sell = self
            .rpc
            .read_required(
                sell_token_addr,
                Erc20::balanceOfCall {
                    owner: ephemeral_addr,
                },
                BlockId::latest(),
            )
            .await?;
        let arrived_u128: u128 = arrived_sell.try_into().unwrap_or(0);
        if arrived_u128 == 0 {
            return Err(Failure::new(
                Code::Rejected,
                "No arrived balance on ephemeral swap signer.",
                "swap arrived zero",
            ));
        }

        if quote.rail == "cow" {
            // Approve CoW GPv2 VaultRelayer from ephemeral signer, simulate via eth_simulateV1, then sign & submit EIP-712 order.
            let approve_tx =
                chain::approve(sell_token_addr, real_rails::COW_VAULT_RELAYER, arrived_u128)
                    .from(ephemeral_addr);
            let gas_used = chain::simulate(self.rpc.primary(), vec![approve_tx.clone()]).await?;
            let (max_fee, priority_fee) = chain::fees(self.rpc.primary()).await?;
            let priced = approve_tx
                .with_gas_limit(gas_used[0].saturating_add(gas_used[0] / 4).max(46_000))
                .with_max_fee_per_gas(max_fee)
                .with_max_priority_fee_per_gas(priority_fee);
            let _ = self.submit(&ephemeral_signer, vec![priced], report).await?;

            let order = real_rails::Order {
                sellToken: sell_token_addr,
                buyToken: buy_token_addr,
                receiver,
                sellAmount: U256::from(arrived_u128),
                buyAmount: U256::from(min_buy_units),
                validTo: u32::try_from(quote.expires_at_unix.max(now_unix + 300))
                    .unwrap_or(u32::MAX),
                appData: real_rails::cloak_cow_app_data_hash(),
                feeAmount: U256::ZERO,
                kind: "sell".to_owned(),
                partiallyFillable: false,
                sellTokenBalance: "erc20".to_owned(),
                buyTokenBalance: "erc20".to_owned(),
            };
            let signed =
                real_rails::sign_cow_order(self.network.chain_id(), &order, &ephemeral_signer)?;
            let order_uid =
                real_rails::submit_cow_order(self.network.chain_id(), circuit_id, &order, &signed)
                    .await?;
            if let Some(rec) = self
                .ephemeral_vaults
                .iter_mut()
                .find(|v| v.address_index == idx)
            {
                rec.activation_tx_hash = Some(order_uid.clone());
                // CoW order submission is asynchronous; mark `"order_submitted"` (not
                // `"activated"`) so the ephemeral vault stays visible and sweepable if unfilled.
                rec.activation_status = Some("order_submitted".to_owned());
                rec.status = "order_submitted".to_owned();
            }
            return Ok((order_uid, mode));
        }

        if quote.rail == "across"
            && let Some(spoke_pool) = real_rails::across_spoke_pool(self.network.chain_id())
        {
            let (exclusive_relayer, quote_timestamp, fill_deadline, exclusivity_deadline) =
                match across_meta {
                    Some(meta) => (
                        meta.exclusive_relayer,
                        meta.quote_timestamp,
                        meta.fill_deadline,
                        meta.exclusivity_deadline,
                    ),
                    None => (
                        Address::ZERO,
                        u32::try_from(now_unix).unwrap_or(0),
                        u32::try_from(now_unix.saturating_add(21_600)).unwrap_or(u32::MAX),
                        0,
                    ),
                };
            let params = real_rails::AcrossDepositV3Params {
                depositor: ephemeral_addr,
                recipient: receiver,
                input_token: sell_token_addr,
                output_token: buy_token_addr,
                input_amount: U256::from(arrived_u128),
                output_amount: U256::from(min_buy_units),
                destination_chain_id: quote.destination_chain_id,
                exclusive_relayer,
                quote_timestamp,
                fill_deadline,
                exclusivity_deadline,
                message: alloy::primitives::Bytes::new(),
            };
            let approve_tx =
                chain::approve(sell_token_addr, spoke_pool, arrived_u128).from(ephemeral_addr);
            let deposit_tx = TransactionRequest::default()
                .from(ephemeral_addr)
                .to(spoke_pool)
                .input(real_rails::encode_across_deposit_v3(&params).into());
            let raw_txs = vec![approve_tx, deposit_tx];
            let gas_used = chain::simulate(self.rpc.primary(), raw_txs.clone()).await?;
            let (max_fee, priority_fee) = chain::fees(self.rpc.primary()).await?;
            let priced_txs: Vec<TransactionRequest> = raw_txs
                .into_iter()
                .zip(gas_used)
                .map(|(tx, used)| {
                    tx.with_gas_limit(used.saturating_add(used / 4).max(46_000))
                        .with_max_fee_per_gas(max_fee)
                        .with_max_priority_fee_per_gas(priority_fee)
                })
                .collect();
            let hashes = self.submit(&ephemeral_signer, priced_txs, report).await?;
            let bridge_hash = hashes
                .last()
                .map(ToString::to_string)
                .unwrap_or(unshield_hash);
            if let Some(rec) = self
                .ephemeral_vaults
                .iter_mut()
                .find(|v| v.address_index == idx)
            {
                rec.activation_tx_hash = Some(bridge_hash.clone());
                rec.activation_status = Some("activated".to_owned());
                rec.status = "activated".to_owned();
            }
            return Ok((bridge_hash, mode));
        }

        Ok((unshield_hash, mode))
    }

    async fn sync_to(&mut self, target: u64, report: &Report) -> Result<(), Failure> {
        let mut cursor = self.railgun.synced_block();
        let step = if self.network.is_test() {
            5_000
        } else {
            50_000
        };
        report(Progress::Sync {
            block: cursor,
            target,
        });
        while cursor < target {
            let next = target.min(cursor.saturating_add(step));
            beating(
                self.railgun.sync_history_to(next),
                report,
                Progress::Sync {
                    block: cursor,
                    target,
                },
            )
            .await?;
            cursor = self.railgun.synced_block().max(next);
            report(Progress::Sync {
                block: cursor,
                target,
            });
        }
        let synced_block = self.railgun.synced_block();
        beating(
            self.railgun.refresh_proofs(),
            report,
            Progress::Sync {
                block: synced_block,
                target,
            },
        )
        .await
    }

    async fn snapshot(&mut self, block: u64) -> Result<Snapshot, Failure> {
        let at = BlockId::number(block);
        let usdc = self.network.usdc();
        let usdc_details = self.usdc_token(at).await?;
        let mut held = self.private_balances().await;
        let (usdc_available, usdc_pending) = held.remove(&usdc).unwrap_or_default();
        let mut private = vec![private_row(
            usdc,
            usdc_details.clone(),
            usdc_available,
            usdc_pending,
        )];
        for (token, (available, pending)) in held {
            if available.is_zero() && pending.is_zero() {
                continue;
            }
            let Some(details) = self.token(token, at).await? else {
                continue;
            };
            private.push(private_row(token, details, available, pending));
        }

        let public = match &self.keys.public {
            Some(signer) => {
                let owner = signer.address();
                let eth = self.rpc.eth_balance(owner, at).await?;
                let usdc_public = self
                    .rpc
                    .read_required(usdc, Erc20::balanceOfCall { owner }, at)
                    .await?;
                vec![
                    PublicBalance {
                        token: None,
                        symbol: "ETH".to_owned(),
                        decimals: 18,
                        amount: eth.to_string(),
                    },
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

        Ok(Snapshot {
            block,
            private,
            public,
        })
    }

    async fn private_balances(&mut self) -> BTreeMap<Address, (U256, U256)> {
        let mut held: BTreeMap<Address, (U256, U256)> = BTreeMap::new();
        for entry in self.railgun.balances(self.keys.railgun.address()).await {
            let AssetId::Erc20(token) = entry.asset else {
                continue;
            };
            let (available, pending) = held.entry(token).or_default();
            match entry.poi_status {
                None | Some(PoiStatus::Valid) => *available += U256::from(entry.amount),
                Some(_) => *pending += U256::from(entry.amount),
            }
        }
        held
    }

    async fn token(&mut self, address: Address, at: BlockId) -> Result<Option<Token>, Failure> {
        if let Some(token) = self.tokens.get(&address) {
            return Ok(Some(token.clone()));
        }
        let symbol = chain::read(self.rpc.primary(), address, Erc20::symbolCall {}, at).await?;
        let decimals = chain::read(self.rpc.primary(), address, Erc20::decimalsCall {}, at).await?;
        let (Some(symbol), Some(decimals)) = (symbol, decimals) else {
            return Ok(None);
        };
        let token = Token { symbol, decimals };
        self.tokens.insert(address, token.clone());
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
            .map(|token| token.symbol)
            .ok_or_else(|| Failure::invalid_request("That token is not valid.", "token"))
    }

    /// Refuses a move the balances cannot cover (including any shielded broadcaster fee).
    async fn check_funds(
        &mut self,
        chosen: &Move,
        owner: Address,
        fee_output: Option<&FeeOutput>,
    ) -> Result<(), Failure> {
        match chosen {
            Move::Deposit {
                token: None,
                amount,
            } => {
                let eth = chain::eth_balance(self.rpc.primary(), owner, BlockId::latest()).await?;
                if eth < U256::from(*amount) {
                    return Err(short("Not enough ETH in the public wallet."));
                }
            }
            Move::Deposit {
                token: Some(token),
                amount,
            } => {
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
                let (available, pending) = self
                    .private_balances()
                    .await
                    .remove(token)
                    .unwrap_or_default();
                let fee = fee_output.map_or(0u128, |f| f.amount);
                let needed = U256::from(*amount) + U256::from(fee);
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

    /// Refuses a self-broadcast move whose network fee the public ETH cannot cover.
    async fn check_network_fee(
        &self,
        chosen: &Move,
        owner: Address,
        network_fee: U256,
    ) -> Result<(), Failure> {
        let eth = chain::eth_balance(self.rpc.primary(), owner, BlockId::latest()).await?;
        match chosen {
            Move::Deposit {
                token: None,
                amount,
            } if eth < U256::from(*amount) + network_fee => {
                Err(short("Leave some ETH for the network fee."))
            }
            _ if eth < network_fee => Err(short(
                "Not enough ETH in the public wallet to pay the network fee.",
            )),
            _ => Ok(()),
        }
    }

    /// Reads the RAILGUN pool's current shield/unshield fee (across quorum RPCs when active).
    async fn protocol_fee(&self, chosen: &Move) -> Result<u128, Failure> {
        let pool = self.network.config().railgun_smart_wallet;
        let at = if self.rpc.quorum_active() {
            BlockId::number(self.rpc.block_number().await?)
        } else {
            BlockId::latest()
        };
        let basis_points = match chosen {
            Move::Deposit { .. } => {
                self.rpc
                    .read_required(pool, RailgunPool::shieldFeeCall {}, at)
                    .await?
            }
            Move::Spend {
                to: Destination::Public(_),
                ..
            } => {
                self.rpc
                    .read_required(pool, RailgunPool::unshieldFeeCall {}, at)
                    .await?
            }
            Move::Spend {
                to: Destination::Private(_),
                ..
            } => return Ok(0),
        };
        Ok(action::protocol_fee(
            chosen.amount(),
            U256::from(basis_points),
        ))
    }

    async fn deposit_transactions(
        &self,
        token: Option<Address>,
        amount: u128,
        owner: Address,
    ) -> Result<Vec<TransactionRequest>, Failure> {
        let recipient = self.keys.railgun.address();
        let (mut transactions, shield) = match token {
            None => (
                Vec::new(),
                self.railgun.shield().shield_native(recipient, amount),
            ),
            Some(token) => {
                let pool = self.network.config().railgun_smart_wallet;
                let allowance = chain::read_required(
                    self.rpc.primary(),
                    token,
                    Erc20::allowanceCall {
                        owner,
                        spender: pool,
                    },
                    BlockId::latest(),
                )
                .await?;
                let approval =
                    (allowance < U256::from(amount)).then(|| chain::approve(token, pool, amount));
                let shield = self
                    .railgun
                    .shield()
                    .shield(recipient, AssetId::Erc20(token), amount);
                (approval.into_iter().collect(), shield)
            }
        };
        transactions.extend(
            shield
                .build(&mut rand::rng())
                .map_err(|_| Failure::internal("shield"))?,
        );
        Ok(transactions
            .into_iter()
            .map(|transaction| transaction.from(owner))
            .collect())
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
            .spends(
                self.keys.railgun.clone(),
                token,
                amount,
                to,
                fee,
                adapt,
                &mut rand::rng(),
            )
            .await
    }

    /// Simulates every transaction against the latest block, then broadcasts and confirms.
    async fn submit(
        &self,
        signer: &PrivateKeySigner,
        transactions: Vec<TransactionRequest>,
        report: &Report,
    ) -> Result<Vec<B256>, Failure> {
        chain::simulate(self.rpc.primary(), transactions.clone()).await?;
        report(Progress::Step {
            step: Step::Sending,
        });
        let pending = chain::broadcast(
            self.rpc.primary(),
            signer,
            self.network.chain_id(),
            transactions,
        )
        .await?;
        report(Progress::Step {
            step: Step::Confirming,
        });
        chain::confirm(pending).await
    }
}

fn same_bridge_asset(sell_symbol: &str, buy_symbol: &str) -> bool {
    let norm = |s: &str| {
        let up = s.trim().to_ascii_uppercase();
        match up.as_str() {
            "USDC" | "USDC.E" => "USDC".to_owned(),
            "ETH" | "WETH" => "ETH".to_owned(),
            _ => up,
        }
    };
    norm(sell_symbol) == norm(buy_symbol)
}

fn resolve_destination_chain_token(
    destination_chain_id: u64,
    symbol: &str,
    explicit_addr: Option<&str>,
) -> Result<(Address, u8), Failure> {
    if let Some((canonical_addr, dec)) =
        real_rails::canonical_token_address(destination_chain_id, symbol)
    {
        return Ok((canonical_addr, dec));
    }
    if let Some(raw) = explicit_addr
        && let Some(addr) = hex_address(raw)
    {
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
        for nf in &op.transaction.nullifiers {
            nfs.push(format!("{nf:#x}"));
        }
    }
    (tree, nfs)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
    gas.iter().fold(U256::ZERO, |sum, figures| {
        sum + U256::from(figures.limit) * U256::from(figures.max_fee)
    })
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

fn out_of_date() -> Failure {
    Failure::new(
        Code::Rejected,
        "This quote is out of date. Get a new quote.",
        "quote",
    )
}
